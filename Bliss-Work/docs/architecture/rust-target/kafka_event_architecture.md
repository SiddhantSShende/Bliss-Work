# Kafka and Event-Driven Architecture (Target)

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/architecture/rust-target/redis_architecture.md` | [Redis Architecture (Target)](#merged-record-redis-architecture-target) | `dbcfbf43ed3423fc` |
> | `docs/architecture/rust-target/websocket_realtime_architecture.md` | [WebSocket and Realtime Architecture](#merged-record-websocket-and-realtime-architecture) | `99b9d37c21ef6677` |
> | `docs/architecture/rust-target/internal_service_communication.md` | [Internal Service Communication](#merged-record-internal-service-communication) | `279f1b976eacc8f9` |


Section 10 of the design brief. Client selection: `rust-rdkafka` (`target_architecture.md` (section "Merged record: Rust Technology Stack Selection") §5).

## 1. Existing topic contracts (AUDIT-VERIFIED, `docs/audits/phase5/kafka_contracts_complete.csv`)

| Topic | Producer | Known consumer groups | Partitions | Notes |
|---|---|---|---|---|
| `auth.events` | auth-svc | `ws-gateway-prod` (broadcast) | not individually counted | Zero messages ever observed in the inspected sandbox |
| `task.events.v1` | task-svc | `ws-gateway-prod`, `task-svc` | not individually counted | Zero messages ever observed |
| `messaging.events.v1` | messaging-svc | `ws-gateway-prod`, `messaging-svc`, `messaging-svc-inbox-tasks` | not individually counted | Zero messages ever observed |
| `notification.events.v1` (+ `.dlq`) | notification-svc | `notification-svc` | not individually counted | Zero messages ever observed |
| `integration.events.v1` | integrations-svc | `integrations-svc` | not individually counted | Topic exists; traffic not re-checked past Phase 2 |
| `routing.events.v1` | auth-svc (`reporter.py`, 60s cadence) | `auth-routing-site-a` (zero active members — consumer deliberately not started, no `site_endpoint_map` configured in this single-site deployment) | 12 (1 active, by design — producer key is a fixed `site_id`) | The one topic with real, sustained traffic in the inspected sandbox; fully root-caused (Phase 3 §7) as an intentional, harmless single-site no-op, not a bug |
| `ws.fanout.parked.v1` | ws-gateway (`durable/park.go`) | not individually confirmed | not individually counted | DLQ-adjacent parking topic |
| `email-worker-dlq` | email-worker | email-worker (or its relay consumer) | not individually counted | Zero messages ever observed |
| `region-bridge-dlq` | region-bridge (not deployed) | none | not individually counted | Pre-provisioned, zero messages; region-bridge itself not running |
| `billing.events.v1` | billing-svc (lazy producer — connects only on first outbox row) | none observed | n/a | Topic does not exist at all in the inspected sandbox — never produced to |

**Caveat carried forward unchanged**: every traffic figure above describes the disposable sandbox Phase 3 identified, not real production load (`target_architecture.md` (section "Merged record: Current-State Architecture") §1). Do not use these zero-traffic observations as evidence that a topic is unused in reality.

## 2. Event compatibility (mixed-fleet requirement)

Per brief §10.1: a Rust producer for any topic above must remain consumable by the existing Python/Go consumer(s) still running during that topic's migration window, and vice versa. **This cannot be fully specified today** — event payload schemas were never exhaustively documented in any audit phase (OPEN, `api_contract_gaps.md`/`cross_language_test_requirements.md`). Required before any Rust producer/consumer for a given topic ships:
1. Read every existing producer's and consumer's payload-construction/parsing code for that topic.
2. Document the schema (even informally — a JSON Schema or a Rust/Python/Go struct triplet) in `bliss-contracts`.
3. Build the bidirectional mixed-fleet test named in `mixed_fleet_and_rollback_strategy.md` (section "Merged record: Testing and Acceptance Architecture") (`cross_language_test_requirements.md`'s "Old and new Kafka event consumers" proposal): a Rust consumer joining the same group as an existing consumer must handle a message from the existing producer without error, and vice versa.

This is a per-topic, per-service migration-gate item (`mixed_fleet_and_rollback_strategy.md` (section "Merged record: Service Migration Gate Template")), not solved once for the whole system.

## 3. Outbox pattern — see `database_architecture.md` (section "Merged record: Outbox Pattern and Background Jobs") for full detail

Summary: kept exactly. Every service with an `outbox` table keeps writing to it in the same transaction as its business write; a `bliss-outbox` poller (optionally `LISTEN/NOTIFY`-accelerated per `database_architecture.md` (section "Merged record: PostgreSQL Trigger and Function Preservation")'s `outbox_wake_after_insert` row) publishes to Kafka; `consumed_events`/idempotency-key tables on the consume side are preserved per-service. **A database commit is never treated as proof of Kafka delivery** — the outbox table remains authoritative, matching the existing design's own stated philosophy (AUDIT-VERIFIED, Phase 5 §11, `outbox_wake_after_insert`'s own comment: "never the record").

## 4. Event versioning

**Decision**: adopt an explicit `v1`/`v2`-style topic suffix convention for any **new** event shape introduced during the Rust migration (several topics already follow this, e.g. `task.events.v1`, `messaging.events.v1` — DESIGN-DECISION: formalize this as the house convention rather than introduce a schema registry). A Rust consumer for an existing topic must tolerate unknown fields in a message (forward compatibility — `serde`'s default behavior for structs without `#[serde(deny_unknown_fields)]`, which `bliss-contracts` DTOs must not set for Kafka payload types). Deprecating an old event version follows the same expand-and-contract discipline as `database_architecture.md` (section "Merged record: Database Migration Strategy (Schema Evolution Policy)"): a new version is added alongside the old one; the old version is only removed once every consumer group has migrated.

**No schema registry is introduced.** The existing system has operated without one across 11 topics; introducing one now would add a new piece of infrastructure every remaining Python/Go service would also need to adopt during the mixed-fleet window, for a benefit (centralized schema evolution tooling) that is not required by anything in this migration's actual constraints. This follows the brief's explicit instruction not to add unjustified new event-platform complexity.

## 5. Broadcast vs. routed consumer-group topology — a Rust client must support both

`ws-gateway`'s Kafka client must be able to run either as `ws-gateway-<nodeId>` (one group per pod, broadcast mode, currently deployed) or as the single stable group `delivery-svc` (routed mode, built, never deployed) — because the production topology may change between when the Rust port starts and finishes (AUDIT-VERIFIED risk, Phase 4 §11's own note). `rust-rdkafka`'s consumer-group configuration supports both without any code-path branching beyond which `group.id` is configured — this is a configuration decision, not a design fork. See `kafka_event_architecture.md` (section below) §5 for the full broadcast/routed comparison.


---

## Merged record: Redis Architecture (Target)

> **Former file:** `docs/architecture/rust-target/redis_architecture.md` (last modified 2026-11-13, SHA-256 `dbcfbf43ed3423fc…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 9 of the design brief. Client selection is in `rust_technology_stack.md` §4 (fred); this document is the contract.

### 1. Contracts that MUST remain byte-for-byte compatible (do not rename, do not reformat)

| Key/channel | Owner | Must stay identical because | Evidence |
|---|---|---|---|
| `authz:v:<user_id>` | auth-svc writes; every service reads | Live, exact cross-language contract today between Python (`authz_version`) and Go (`authzver`) — confirmed by direct side-by-side source read, not just similar naming | AUDIT-VERIFIED, Phase 4 §7 |
| `authz:ready` | auth-svc writes; every service reads | Fail-closed sentinel every service's guard checks | AUDIT-VERIFIED |
| `authz:changed` (pub/sub channel) | auth-svc publishes; ws-gateway subscribes | Mid-session revocation announcement | AUDIT-VERIFIED, Phase 1 §7 |
| `orgsusp:<org_id>` | auth-svc writes; every service + ws-gateway read | Org-suspension flag | AUDIT-VERIFIED |
| `orgsusp:changed` (pub/sub channel) | auth-svc publishes; ws-gateway subscribes | Org-suspension announcement | AUDIT-VERIFIED |
| `presence:u:<user_id>`, `presence:o:<org_id>` (ZSETs) | ws-gateway only | Internal to ws-gateway, no cross-language reader, but renaming mid-migration would break a rolling (old-binary + new-binary) deploy of ws-gateway itself | AUDIT-VERIFIED, Phase 2 §5 |
| `outbox:user:<user_id>` (ZSET, replay outbox) | ws-gateway only | Same reasoning — a mixed-version ws-gateway fleet during its own rolling Rust cutover must agree on this key | AUDIT-VERIFIED |
| `node:<node_id>` | ws-gateway only | Cross-node push routing | AUDIT-VERIFIED (existence); internal structure INFERRED, not independently re-verified |

A Rust implementation of any service touching these keys must use the **identical literal strings**, not a reasonable-looking variant (e.g. not `authz_version:` instead of `authz:v:`). This is a compatibility requirement, not a style preference — during any mixed-fleet window, a Rust auth-svc and a still-running Go messaging-svc read and write the same Redis instance.

### 2. Internal implementation details that MAY be redesigned

- The Lua script implementing `authz_publish.py`'s "set only if newer" conditional write is an **implementation detail** of auth-svc's own publish loop — a Rust rewrite may reimplement the same atomicity guarantee with a different Lua script or with `fred`'s native atomic primitives, as long as the **externally observable behavior** (never let an out-of-order write clobber a newer `authz:v:*` value) is preserved. No other service reads this script's internals.
- `captcha:<captcha_id>`'s Lua `eval` body (never extracted in any audit phase, OPEN) is auth-svc-internal; a Rust captcha implementation may use a different internal mechanism as long as the external `captcha:<id>` hash+TTL contract (if anything else ever reads it — not found in any phase) is preserved. Confirm no other service reads this key before assuming full freedom here (OPEN, verify during auth-svc's migration gate).
- `authrl:<method>:<path>:<ip>` (auth-svc's hand-rolled rate limiter) — internal; a Rust rate limiter may use any internal key format.
- 5 of 6 Python services' rate limiting via `slowapi`/`limits` — that library's internal Redis key format is **not** a BlissWork contract (nothing else reads it) — a Rust rate-limiting equivalent does not need to match it, but must pick and document **its own** consistent format across all Rust services that need rate limiting (DESIGN-DECISION: one shared `bliss-ratelimit` pattern, not a per-service ad-hoc one — avoiding the current system's own inconsistency of "5 services share a library, 1 has nothing" without silently fixing billing-svc's gap, see D-01).
- `ws-gateway`'s `s.tag(id)` wrapper (applied to every key, body never read in any of 5 phases — OPEN) is plausibly a Redis-Cluster hash-tag convention. A Rust port should read this wrapper's actual body before porting (part of ws-gateway's migration gate) rather than assume its purpose.
- `org_admins:{org_id}` (notification-svc) and `donation_order:{id}` (billing-svc) — named by grep only, never opened in any phase (OPEN). Confirm their actual read/write call sites during each service's own migration gate before deciding whether they're externally observable contracts or purely internal.

### 3. Unknowns requiring further verification before full confidence

- Live Redis `INFO`/keyspace statistics have never been obtained in any audit phase, by deliberate choice (the Redis password was never retrieved without authorization) — OPEN, see `open_decisions_and_blockers.md`. This affects capacity planning (`performance_and_capacity_requirements.md`), not correctness.
- Exact TTL values for `authrl:*` and `captcha:*` (named constants, not extracted) — OPEN, confirm during each service's migration gate.

### 4. Rust design for Redis access (`bliss-redis` crate)

- One `fred::RedisPool` per service, matching today's one-client-per-service model.
- Named-constant key-builder functions for every row in §1's table (e.g. `AuthzKeys::version(user_id) -> String`), so no call site constructs these strings ad hoc — this is the single most effective guard against an accidental rename during the port.
- Pub/sub subscriptions (`authz:changed`, `orgsusp:changed`) use `fred`'s dedicated subscriber connection, matching the existing architectural pattern of a separate connection for pub/sub vs. command execution (standard Redis client practice, consistent with — though not independently confirmed as identical to — the existing Python/Go clients' own connection management).
- Atomicity: reuse Lua `EVAL` via `fred`'s scripting support for any port of `authz_publish.py`'s conditional-set logic; use `fred`'s native `MULTI`/pipeline support for ws-gateway's ZSET operations, matching the existing pipelined-pattern Redis access.

### 5. Rate limiting — deliberate consistency improvement, not silently fixing a flagged gap

Today: 5 of 6 Python services use `slowapi`; billing-svc has none (BW4-01). The target design's `bliss-ratelimit` pattern will be available to every Rust service including billing-svc — but **applying it to billing-svc's Rust port is explicitly gated on D-01**, not a default. See `open_decisions_and_blockers.md` and `rls_and_tenant_isolation_design.md` §3.


---

## Merged record: WebSocket and Realtime Architecture

> **Former file:** `docs/architecture/rust-target/websocket_realtime_architecture.md` (last modified 2026-11-13, SHA-256 `99b9d37c21ef6677…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 11 of the design brief — one of the two highest-risk workstreams in this entire migration (the other is `cryptography_and_key_management.md`'s dynamic verification gap). ws-gateway's existing Go implementation contains deliberately-engineered, incident-informed concurrency invariants that a naive Rust rewrite using only "a standard Rust WebSocket framework" will not reproduce automatically. Every item below must be ported as an explicit invariant, not re-derived from first principles.

### 1. Non-negotiable invariants to port (AUDIT-VERIFIED, Phase 1 §7, full source read)

| Invariant | Current Go mechanism | Rust translation |
|---|---|---|
| Bounded per-connection send buffer, non-blocking fan-out | 64-slot buffered channel (`make(chan []byte, 64)`) — deliberately not 512, because `n×24` bytes/connection allocation OOM'd a pod near 13k sockets at 512 in production | `tokio::sync::mpsc::channel(64)` (bounded), same capacity; **the exact 64 figure and its incident-derived rationale must be ported as a documented constant, not silently changed** — any change to this number is a capacity decision requiring the same kind of load-test evidence that produced the original, not an arbitrary Rust-era tuning pass |
| Shed-and-replay on full buffer | A full buffer closes the connection (shed), not queue — because every event is durably written to the per-user Redis replay outbox **before** fan-out, so a shed client recovers on reconnect via dedup-by-`eventId` | `try_send` on the bounded `mpsc::Sender`; on `TrySendError::Full`, close the connection exactly as Go does. The write to the Redis replay outbox must complete (or be guaranteed to complete) **before** the fan-out attempt, preserving at-least-once-delivered/exactly-once-observed semantics — this ordering is the correctness-critical part, not the buffer size |
| Race-guarded teardown ordering | `writerStopWait`/`workerStopWait` (5s bounds) drain the heartbeat goroutine and the connect-time presence-registration goroutine **before** presence is withdrawn — preventing a heartbeat landing after cleanup's `ZREM` from re-adding a "ghost" online entry (a documented prior incident) | A `tokio::sync::Notify` or `CancellationToken`-gated shutdown sequence with an explicit two-phase drain (await both the heartbeat task and the presence-registration task's completion, with a 5s timeout, before issuing the presence-withdrawal `ZREM`) — the ordering, not just the existence of a shutdown path, is what must be preserved |
| Mid-connection authorization re-check | 20-second ping tick re-checks token expiry **and** `CheckAuthz` against the live authorization-version signal; fail-closed on a Redis error; `CloseSession`/`CloseUserBelow`/`CloseOrg` allow immediate targeted disconnect, with the ping tick as backstop | A `tokio::time::interval(Duration::from_secs(20))` task per connection (or a shared interval driving a scan over all connections — an implementation choice, not a correctness one) calling `bliss-authz`'s guard; any Redis error closes the connection, never allows it through |
| WebRTC signaling bypass | `rtc.offer`/`rtc.answer`/`rtc.ice`/`rtc.cancel` are explicitly **not** persisted to the replay outbox or produced to Kafka — direct peer-to-peer via local fan-out or cross-node push; rate-limited 200 frames/sec/connection, non-fatal `rtc.rate_limited` signal on excess; `fromUserId` always server-stamped from verified JWT claims, cross-org signaling rejected | Same bypass path in Rust — these 4 frame types never touch `bliss-outbox`/`bliss-kafka`; a per-connection token-bucket rate limiter (`governor` crate or equivalent) at 200/sec; `fromUserId` is read only from the already-verified `Claims`, never from the client-supplied frame |
| Durable delivery / DLQ classification | `PartialError` distinguishes which bulk-outbox recipients failed from a blanket failure; Redis errors classified "rejected" (park, won't succeed on retry) vs. "transient" (always retry, never park) | A Rust `enum RedisFailureClass { Rejected, Transient }` classification function, ported 1:1 from the existing Go classification logic (`durable/park.go`/`retrier.go`) — this classification list itself must be read and copied, not re-derived from general Redis-error-handling intuition |
| Connection registers presence across **every** org the user belongs to | Fixes a documented prior bug (multi-org user appearing offline in one org while active in another); runs off the hot path (async, bounded await) because it costs 3 Redis calls per org | Same multi-org registration, run as a spawned Tokio task with a bounded timeout, off the accept path |

### 2. Connection lifecycle (brief §11.1)

Establishment → authentication (JWT verify via `bliss-auth`) → registration (presence across every org, async per above) → subscription → message delivery (bounded channel, shed-and-replay) → heartbeat (ping tick, §1) → authorization revocation check (same ping tick) → disconnect → teardown (race-guarded ordering, §1) → recovery (replay-outbox-backed reconnect). **Concurrency invariant, stated explicitly**: no cleanup step (presence withdrawal) may run concurrently with a heartbeat or registration task that could still write presence data — this is exactly the ordering `writerStopWait`/`workerStopWait` enforces today and must be preserved by an equivalent explicit join/await, not merely "spawn and hope the scheduler orders it correctly."

### 3. Broadcast versus routed mode (brief §11.2)

| Dimension | Broadcast (currently deployed) | Routed (`delivery-svc`, built, never deployed) |
|---|---|---|
| Current behavior | Each pod runs its own consumer group (`ws-gateway-<nodeId>`); full stream replicated to every pod; each pod discards everything not addressed to its own locally-connected users | A single stable consumer group (`delivery-svc`) partitions the stream exactly once; `delivery-svc` looks up the target user's current node via the node registry and pushes via `/internal/push` HTTP |
| Target behavior | Identical — ported unchanged | Identical — ported unchanged; the Rust Kafka client config differs only in `group.id` (`kafka_event_architecture.md` §5) |
| Consumer-group semantics | One group per pod | One shared group across `delivery-svc` replicas — standard Kafka rebalancing on replica death, not bespoke code |
| Delivery responsibilities | Each pod serves only its own connections | `delivery-svc` fans out to whichever `ws-gateway` node holds the target connection |
| Failure modes | Pod death loses only that pod's connections (clients reconnect elsewhere); **broadcast mode does not scale Kafka consumption cost with pod count — adding pods adds socket capacity but not consumption-cost reduction** | A `delivery-svc` replica death triggers ordinary Kafka rebalance; the specific untested interaction is whether in-flight parked/retried deliveries (the `durable` package's state) are correctly resumed by whichever replica inherits the partition — **this was never traced or tested in any audit phase** (OPEN) |
| Migration implications | No change required to deploy this mode in Rust — it is today's default | **Do not treat a Rust port of routed mode as validated by source inspection alone.** The existing `loadtest/` harness has real historical profiling data for broadcast mode at 0/500/1500/2400 connections and *zero* evidence of exercising routed mode, node failure, or Kafka rebalance (AUDIT-VERIFIED, Phase 3 §9, confirmed by grep). A Rust `delivery-svc` must not go live in production before the validation plan in §6 below runs, regardless of how confident the Rust implementation looks from reading the Go source it was ported from |

**This document does not redesign or enable routed mode as an incidental part of the Rust migration** — per the brief's explicit instruction. It specifies how a Rust port preserves both modes as configuration options, same as today.

### 4. Backpressure policy (brief §11.3)

- Full buffer → shed (close), never silently drop or unboundedly queue (§1).
- Slow clients → shed and rely on replay-outbox recovery on reconnect, not a per-client slow-path exemption.
- Dropped messages → never — "dropped" in this design means "shed from the live channel, but already durably in the replay outbox," which the client recovers via dedup-by-`eventId` on reconnect. True message loss would be a regression, not an accepted tradeoff.
- Queue limits → the 64-slot bound is the only queue; there is no secondary unbounded queue anywhere in the design.
- Per-connection memory budget → bounded by the 64-slot channel's fixed allocation (ported exactly, including its known allocation-size sensitivity — `n×24` bytes was the Go-specific cost that caused the original OOM at 512; the equivalent Rust `mpsc::channel`'s per-slot cost must be measured during implementation, not assumed identical, since Rust's and Go's channel internals differ).
- Global memory limits → not found as an explicit mechanism in any audit phase (OPEN — carried forward, not newly discovered as missing by this phase; confirm during ws-gateway's migration gate whether one exists at the process level, e.g. a connection-count cap, before assuming none is needed in Rust).
- Cancellation/graceful shutdown → `hub.CloseAll()`'s equivalent: a Rust shutdown signal iterates every live connection, closes each cleanly so clients reconnect elsewhere rather than being dropped abruptly (AUDIT-VERIFIED, Phase 1 §14).

### 5. Realtime testing requirements (brief §11.4) — see `testing_and_acceptance_architecture.md` for the full test-layer design

Required before claiming equivalence, **not optional**: concurrent connection creation/disconnect under load; authentication revocation mid-connection; buffer saturation (reproducing the 512→64 incident's conditions at smaller scale to confirm the shed path, not just that it compiles); slow-client simulation; replay correctness after shed; duplicate-event rejection; event ordering; multi-device delivery; **Kafka rebalance under routed mode** (the one specifically-flagged untested interaction); reconnection storms. **A Rust ws-gateway is not equivalent merely because it uses async Rust** — equivalence is proven by running the ported Go test suite's actual scenarios (46 files, including `presence_heartbeat_race_test.go`, `authz_e2e_test.go`, `hijack_timeout_test.go`, `shutdown_test.go`) against the Rust implementation, translated alongside the code rather than written after (AUDIT-VERIFIED recommendation, Phase 1 §17, reaffirmed by this phase).

### 6. Validation plan for routed mode before any production activation (ported from Phase 3 §9's design, not executed by this phase)

1. Stand up a separate, isolated compose stack (never the real production host) with the Rust `delivery-svc` enabled.
2. Re-run the existing `loadtest/k6/websockets.js` + `ws-step.sh` harness unmodified, at the same 500/1500/2400-connection tiers already profiled for broadcast mode, for a directly comparable baseline.
3. Add the one scenario the existing suite lacks: kill a `delivery-svc` replica mid-test; confirm Kafka rebalances orphaned partitions within an expected window and no client-visible message loss occurs (checked via the replay-outbox/dedup mechanism).
4. Only after both runs produce comparable, understood results should routed mode be considered for production — and that decision is explicitly out of this architecture-design phase's scope.


---

## Merged record: Internal Service Communication

> **Former file:** `docs/architecture/rust-target/internal_service_communication.md` (last modified 2026-11-13, SHA-256 `279f1b976eacc8f9…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Covers the brief's internal-API portion of §6.3/§12.4, backed by `docs/audits/phase5/internal_api_contracts.csv` (AUDIT-VERIFIED, all rows COMPONENT-ONLY — none of these contracts has been opened to full request/response/retry/idempotency depth in any audit phase).

### 1. Known internal relationships (contract depth: COMPONENT-ONLY for all seven)

| Caller | Receiver | Protocol | Auth mechanism | Status |
|---|---|---|---|---|
| sticky-relay | sticky-svc | HTTP (`STICKY_INTERNAL_BASE` config) | internal auth, not decoded | COMPONENT-ONLY |
| `delivery-svc` (routed mode only, not deployed) | ws-gateway `/internal/push` | HTTP | `WS_GATEWAY_INTERNAL_TOKEN`-named env var, not decoded | COMPONENT-ONLY |
| ws-gateway delivery-ack dispatcher | messaging-svc `/internal/messages/delivered` | HTTP, batched | `MESSAGING_INTERNAL_TOKEN`-named env var, not decoded | COMPONENT-ONLY |
| auth-svc | doc-converter | HTTP (`doc_converter_client.py`) | not opened | COMPONENT-ONLY (conversion is idempotent by construction — same input produces same output) |
| task-svc | messaging-svc (`task_discussions` bridging) | protocol not confirmed (HTTP or Kafka) | not opened | COMPONENT-ONLY |
| (various) | auth-svc `/internal/*`, `/internal/v1/admin/*` | HTTP | distinct internal-auth dependency, INFERRED from prefix convention only | COMPONENT-ONLY |
| (various, likely notification-svc/ws-gateway/task-svc) | messaging-svc `internal_*.go` handlers | HTTP, `X-Internal-Token` header pattern | header pattern confirmed by grep, not decoded | COMPONENT-ONLY |

### 2. Target design

**Decision: keep every internal relationship as direct service-to-service HTTP, authenticated by a shared internal-auth mechanism, consolidated into the `bliss-internal-auth` crate (`cargo_workspace_design.md`).** No internal API gateway or service mesh is introduced — the brief explicitly cautions against unnecessary microservices/abstractions, and nothing in the evidence base identifies a problem (discovery, load balancing, mTLS gap) that a mesh would solve and direct HTTP does not already solve adequately for ~7 known call sites.

#### Per-relationship Rust target
- **sticky-relay → sticky-svc**: unchanged shape — an HTTP client with the same base-URL config pattern, `bliss-internal-auth` for the token.
- **`delivery-svc` → ws-gateway `/internal/push`**: unchanged — both are the same Rust crate's binaries (`rust_service_architecture.md`); this becomes an internal contract between two binaries built from one `Cargo.toml` workspace member, formalized with a `bliss-contracts` DTO.
- **ws-gateway → messaging-svc `/internal/messages/delivered`**: unchanged, batched semantics preserved exactly (the existing batching behavior — "batches client `message.ack` frames" — must be read from source and ported, not re-derived, since no phase recorded its batch-size/interval parameters — OPEN, confirm during ws-gateway's migration gate).
- **auth-svc → doc-converter**: unchanged; idempotent-by-construction simplifies this to the lowest-risk internal relationship in the system.
- **task-svc ↔ messaging-svc**: the protocol itself (HTTP vs. Kafka) must be confirmed by reading `task_discussions`-bridging source **before** either service's Rust port begins, since the migration-gate requirement ("its database behavior is documented," `service_migration_gate_template.md`) cannot be satisfied with an unconfirmed protocol for a cross-service dependency. This is flagged as a specific, bounded pre-migration task for whichever of task-svc/messaging-svc ports first.
- **`/internal/*` family generally**: a Rust service exposing `/internal/*` routes must use the same `bliss-internal-auth` crate as every other Rust service, closing BW-05's duplication for this specific concern — today it is `internal_auth` (Python) vs. `internalauth` (Go), each independently maintained with unverified parity (OPEN, all 5 phases).

### 3. Mandatory pre-migration closure item

Every row in §1 is at COMPONENT-ONLY contract depth. Per `service_migration_gate_template.md` gate item 1 ("API contracts documented"), **no service may be ported until its own outbound and inbound internal-API relationships are opened to at least request/response-shape depth** — this is not a system-wide blocker (it does not require closing all 7 relationships before any service ports), it is a per-service gate: e.g. sticky-relay's port requires opening its call into sticky-svc; it does not require opening ws-gateway's delivery-ack dispatcher.
