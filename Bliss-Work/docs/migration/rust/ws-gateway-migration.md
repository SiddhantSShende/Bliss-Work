# ws-gateway / delivery-svc / outbox-redrive migration

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/migration/rust/delivery-svc-audit.md` | [delivery-svc / outbox-redrive independent audit (inventory entries 15 and 16)](#merged-record-delivery-svc--outbox-redrive-independent-audit-inventory-entries-15-and-16) | `f7c711030ed0bdf6` |


These are three independently runnable binaries in the existing Rust
`ws-gateway` package. They remain part of one bounded context; this does not
create three microservices or replace the legacy Go image.

## Status

| Deployment mode | Rust status | Functional parity | Deployment | Next milestone |
|---|---|---|---|---|
| Main `ws-gateway` | IMPLEMENTATION_IN_PROGRESS | PARTIAL; no live Go/Rust differential run | Non-production overlay added; not production-ready | JWT renewal, presence snapshots, signaling/ack routes, signed push and differential tests |
| `delivery-svc` | IMPLEMENTATION_IN_PROGRESS | PARTIAL; no Kafka/Go differential run | Existing non-production overlay | Real Kafka rebalance/commit/recovery and multi-node tests |
| `outbox-redrive` | IMPLEMENTATION_IN_PROGRESS | PARTIAL; no end-to-end redrive run | Operator mode in non-production overlay | Real Kafka/Redis crash-recovery and replay-order tests |

## Main WebSocket gateway increment

The new `rust-services/ws-gateway/src/bin/ws-gateway.rs` binary currently
implements:

- `/ws` bearer authentication through the shared JWKS/AuthzGuard path, with
  the legacy `token` query parameter fallback;
- the Go origin allowlist: exact configured origin, Electron `null`/`file://`/
  `app://`, and loopback only when the configured web origin is not HTTPS;
- per-node and per-user connection caps, bounded 64-frame queues, and shedding
  connections whose outbound queues are full;
- ready/replay handshake on `hello`, the 100-event Redis replay window,
  client `ping`/`pong`, server ping timeout, and bounded writes;
- Redis per-user connection presence, 45-second heartbeat, 120-second stale
  pruning, 10-minute expiry, cluster-tagged keys, and expiring node registry;
- `/internal/push` for routed deliveries and peer broadcasts, with bounded
  request bodies/batches, payload-type separation, constant-time shared-secret
  checking, and explicit opt-in to the legacy caller-header authentication;
- `/healthz`, Redis-backed `/readyz`, Prometheus `/metrics`, and shutdown that
  closes hub registrations and removes node registration.

**Superseded 2026-11-20 (source only, see "Signed internal push" below):** the signed-push
milestone is now written. The gateway is still not production-ready for the other gaps listed below.

## Signed internal push (source only, 2026-11-20; never compiled or run)

Ported from `internal/push/svcjwt.go`, `replay.go`, `push.go` and `internal/server/push.go` into
`rust-services/ws-gateway/src/push.rs`, wired into `bin/ws-gateway.rs` (server) and
`delivery.rs` / `bin/delivery-svc.rs` (client):

- Ed25519 JWT (`X-Internal-Push-JWT`): `iss=ws-gateway`, `aud=["ws-gateway-internal-push"]`, `sub=<role>`,
  `jti`, `iat`, `exp` (30 s minted, 60 s maximum lifetime, 5 s skew), and `bh` = base64url SHA-256 of the
  EXACT body. The role is the role whose configured public key verified the signature
  (`WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC`, `WS_GATEWAY_PUSH_VERIFY_KEY_GATEWAY_PEER`), never a claim.
  The wire format matches the Go signer/verifier in both directions (`ring` Ed25519, `aud` as an array).
- Single-use token ids per node (in-memory, 250,000 ids, fails closed when saturated). Same documented
  limit as Go: per node and per process, so a captured request can be replayed to another node within its
  remaining life, and a restart forgets everything.
- A signed credential is judged alone (no fallback to the header form after a bad signature); the unsigned
  form needs `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` AND a role with no verify key (otherwise
  `downgrade_rejected`). Batch authorization by role (shape, event vocabulary, 50,000 recipients) is
  unchanged in behaviour but moved into the same module with unit tests.
- Metric `ws_push_received_total{result}` now emitted: `delivered`, `missing`, `unauthorized`, `replayed`,
  `replay_guard_full`, `legacy_rejected`, `downgrade_rejected`, `legacy_header_path`, `too_large`,
  `forbidden`, `forbidden_type`.
- delivery-svc signs every push over the exact bytes it sends, and refuses to start without
  `WS_GATEWAY_PUSH_SIGNING_KEY` unless `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` is set (Go behaviour).
- **Bug fixed:** the Rust gateway matched the peer role as `gateway-peer`; the Go constant is
  `ws-gateway-peer`, so a Go peer's pushes would have been refused.
- Startup: the old "must run with legacy auth" requirement is gone; production is still refused, now for the
  accurate reason (renewal, presence snapshots, signalling and the `/presence`, `/turn-credentials` routes
  are unimplemented). An invalid configured verify key is fatal.
- Accepted difference: a push body above 8 MiB is answered by axum with 413 before the handler; Go answers 400.

**Still missing in ws-gateway (each depends on multi-membership claims, which the shared authenticator does
not yet expose, so it was not started):** token renewal and periodic authorization refresh
(`server/renew.go`), org-wide presence snapshots and online/offline transitions, complete `message.ack`
forwarding, RTC/typing/call signalling, replay hydration, hello rate budgets, `/presence`, `/presence/query`,
`/turn-credentials`, and the ~900 lines of Go Prometheus metrics (only `ws_connections` and
`ws_push_received_total` exist). delivery-svc's routing/parking/retry logic (`internal/router`,
`internal/durable`) was not compared line by line in this increment.

## Actual delivery guarantees and gaps

- Kafka delivery remains at-least-once at the consumer/outbox boundary: a
  failed batch seeks back and can be retried after some recipient writes have
  succeeded. The outbox append is the reconnect recovery path.
- Live WebSocket fan-out is best-effort. The gateway reports a recipient as
  accepted when a local bounded queue accepts the frame; it does not wait for a
  client acknowledgement. Queue overflow sheds the connection.
- Replay is capped to 100 buffered events and the legacy outbox retention; the
  client cursor is inclusive, so duplicate events are possible and client
  event-ID deduplication remains necessary.
- Exactly-once delivery is not claimed.
- Still missing: token expiry/renewal and periodic authorization refresh;
  organization-wide presence snapshots and online/offline transitions; complete
  `message.ack` forwarding; RTC/typing/call authorization and signaling; replay
  hydration for compact event references; hello rate budgets; gateway-to-gateway
  signed broadcast auth; and parity coverage for the Go HTTP routes such as
  `/presence`, `/presence/query`, and `/turn-credentials`.
- Only the primary `org_id` and `sub` returned by the shared authenticator are
  available to this first slice. Multi-membership presence reconciliation and
  cross-organization identity behavior must be implemented and tested before
  any migration completion claim.

## Deployment

`rust-services/ws-gateway/Dockerfile` builds all three binaries into one
non-root image. The operator overlay is
`rust-services/ws-gateway/deploy/docker-compose.redrive.yml`; start it only in
non-production and set `WS_GATEWAY_INTERNAL_TOKEN` to a non-empty local secret.
The gateway advertises its internal address via `WS_NODE_ADDRESS`; that address
must be reachable by delivery-svc, not derived from an inbound request.

The legacy Go service and production deployment definitions remain unchanged.
Rollback is to leave the Rust overlay stopped and continue running the existing
Go gateway/delivery/redrive entries. No production traffic or database changes
were made.

## Validation evidence

- `cargo check -p ws-gateway --locked`: PASS (includes all three binaries).
- `cargo test -p ws-gateway -p bliss-redis --locked`: PASS; 9 gateway library
  tests and 5 gateway binary tests passed. The valid-token test uses a local
  Ed25519 JWKS server, completes a WebSocket upgrade, and verifies ping/pong.
  Six generic Redis-client tests and
  the gateway Redis integration test are ignored by this default runner.
- `tests/run-redis-tests.sh`: PASS against an isolated real Redis instance
  (1/1 gateway integration test).
- `cargo clippy -p ws-gateway -p bliss-redis --all-targets --locked -- -D warnings`:
  PASS.
- `rustfmt --edition 2021` on the changed gateway binary: PASS.
- Non-production Compose overlay validation: PASS.
- Docker image build with all three binaries: PASS; the image runs as the
  non-root `app` user.
- Container smoke test against isolated Redis: `/healthz`, `/readyz`, node
  registration, disallowed-Origin `403`, and allowed-Origin/no-token `401`
  passed. The two rejection response bodies are also covered by unit tests.
- Not run: live Go/Rust differential tests, Kafka integration/rebalance tests,
  multi-node or load/failure tests, and
  workspace-wide tests or Clippy. Therefore protocol parity and deployment
  readiness remain partial; no production cutover is approved.


## Gateway-side port, 2026-11-23 (source only; never compiled or run)

Written by the gateway-port session; the delivery-svc routing path (`router.rs`, `park.rs`, `pushclient.rs`,
`route_consumer.rs`, `metrics.rs`, `delivery.rs`) is a separate, concurrent piece of work and is documented where
it lands. All code below is **uncompiled and untested**; the unit tests were written with it and have not run.

| Go source | Rust | What it is |
|---|---|---|
| `contract/{contract,payload,compact}.go` | `src/contract.rs` | `Event::recipients_of` (every case, first-seen dedupe), `delivery_payload` (strips `members`, raw values kept), compact 33-byte replay record. **Fixes divergences in the earlier `delivery.rs::recipients`**: `message.created` omitted the sender, `message.forwarded` routed to members, `mail.delivered` added the recipient, `user.theme_prefs_changed` and the `task.withdrawn` members rule were missing |
| `server/frames.go`, `ratelimit.go` | `src/frames.rs` | token buckets, per-type size ceilings (ping 256 B, hello 512 B, ack 8 KiB, renew 16 KiB), violation budget (50, refill 2/s, then close), 1-per-10 s hello interval, per-user hello budget (burst 6, 0.2/s), ordered per-connection worker queue (32 frames / 256 KiB, one pending hello and one pending renew). Pure state machines with unit tests |
| `delivery/delivery.go` | `src/ack.rs` | `message.ack` batching (500 ms/recipient, 1024 pending cap, UUID-only ids, 256 per POST), 3 attempts with full-jitter backoff, circuit breaker (5 failures, 10 s, half-open), 8 parallel flushes, shutdown drain |
| `hydrate/hydrate.go` | `src/hydrate.rs` | expands compact references through messaging-svc; a failed call is an error (never a silent drop); `eventId` comes from the reference |
| `auth/auth.go` (`Claims`, `normalizeMemberships`) | `src/claims.rs` | memberships, `exp`, `av`, `sid` derived from the **verified** claim map that `verify_bearer_with_claims` already returns. **No shared-authenticator change was needed**: the multi-membership limitation was in the gateway, not in `bliss-auth` |
| `server/turn.go` | `src/turn.rs` | coturn REST credentials (HMAC-SHA1 of `expiry:userId`), STUN-only degradation, `offered`/`unavailable` flag |
| `store/presence.go` | `src/presence_store.rs` + `bliss-redis` `presence_*` | presence keys, reap-then-read, atomic add/remove-if-last (Lua; repair variant for a cluster), `OnlineAmong`, heartbeat TTL cadence |
| `server/metrics.go`, `metrics/metrics.go` (gateway side) | `src/ws_metrics.rs`, `bliss-http-metrics::go` | `http_requests_total{method,path,status}` (Go label names, `unmatched`, `OTHER`, `/metrics` excluded, `/ws` not timed), `ws_*` histogram buckets, zero pre-initialisation |

Shared-crate changes: `bliss-redis::replay_outbox` now returns **bytes** (a compact record is not UTF-8, so the
earlier `Vec<String>` would have failed the whole replay the first time a Go delivery-svc wrote one);
`bliss-redis` gained the presence primitives; `bliss-http-metrics` gained the Go-style middleware.

**Wired into `src/bin/ws-gateway.rs` (source only)**: `/presence`, `/presence/query` (POST only, 500 ids, 1 MiB) and
`/turn-credentials` with the Go auth order and status mapping (503 authorization outage, 403 suspension, else 401);
`FrameLimits::admit` for every inbound message (binary and malformed refusals, size ceilings, abuse close 1008,
hello interval and per-user hello budget, close 1013); `message.ack` into `AckDispatcher` (64 ids per frame);
presence registration, heartbeat (per-socket beat count) and withdrawal across **all memberships**; the
`presence.snapshot` frame on hello; `replay.failed` with `retryAfterMs` and `ws_replay_outcomes_total`; the session
id is no longer dropped from the principal; `http_requests_total{method,path,status}` as the outermost layer;
`ws_*` recorder with buckets and zero pre-initialisation.

**Known deviations of the wiring**: hello still runs inside the read loop (Go uses an ordered per-connection worker
so pings are answered during a slow dependency, audit F-13; every Redis step here is bounded by the client's 250 ms
limit but the hydrate call can take up to 3 x 5 s); a legacy client whose replay read fails is closed (Go keeps the
socket open to avoid a redial storm); `auth.renew`, `rtc.*`, `typing` and `call.*` frames are accepted by the
limiter but then ignored; no `presence.online/offline` broadcast and no offline grace.

**Still missing from the Go gateway** (not started): token renewal (`auth.renew`, `server/renew.go`) and the
authz-announcement/expiry closes; presence transitions (`presence.online/offline` broadcast, grace period,
batching: `presence/*.go`, `server/presence_grace.go`); signalling and call relay (`signal/`,
`server/signalframes.go`); the revoke consumer (`revoke/`); the node registry and peer/cross-node fan-out inside
the gateway (`store/noderegistry.go`, `fanout/`); the blocklist and TTL caches; the writer loop and hello flow
details (`writeloop.go`, `hello.go`: presence snapshot, backpressured burst); the remaining `ws_*` series.
`ws-gateway` is therefore **not** close to complete and keeps its production refusal.

### 2026-11-25 legacy delta

`call.ending_soon` added to the call-event allow-list in `contract.rs` (routed to the producer-chosen `members`, like the other `call.*` types); the
legacy change touched nothing else in ws-gateway. Covered by `calls_go_to_the_producer_chosen_members_and_waiting_is_not_special`.

## delivery-svc routing path, 2026-11-23 (source only; never compiled or run)

Written by the delivery-svc session. **Uncompiled and untested**: the unit tests were written with the code and
have not run. Replaces the single-file `delivery.rs` (kept in the scratchpad only) with a port of the Go routed
path, compared file by file against `internal/router/{router,consumer,asyncpush}.go`, `internal/push/push.go`,
`internal/durable/{park,redrive,startup}.go`, `store/{outbox,noderegistry}.go`, `contract/score.go` and
`cmd/{delivery-svc,outbox-redrive}`.

| Go source | Rust | What it is |
|---|---|---|
| `router/router.go`, `store/outbox.go`, `store/noderegistry.go` | `src/router.rs` | `prepare` (skip unparseable / no-recipient events, strip `members`, compact outbox record, `occurredAt` score), `persist` (500-recipient chunks, 4 in parallel, one pipelined round trip per chunk, **exact per-recipient owed set**, cancel-safe), `dispatch` (pipelined presence read, per-node batches, node-address cache), per-node bounded push queues (128 deep, 256 workers, 3 attempts, idle retire) |
| `router/consumer.go` | `src/route_consumer.rs` | shared group `delivery-svc`, **serial** records, offset moves only after the event is durable (or parked), persist retry with doubling-interval logging, 5 s attempt timeouts, routing give-up after 30 s (`ws_route_abandoned_total`), `ws_route_stuck_seconds`, first start at the END of the topics, one `StuckTracker` across reconnects |
| `durable/park.go` | `src/park.rs` | parked-record v1 wire format (shared with Go and `outbox-redrive`), recipient splitting (2000/record, 900 KiB cap), `ParkPolicy` (3 refusals, or 15 min while Redis is serving other writes), refusal-run tracking, Kafka parker (acks=all through the shared producer) |
| `push/push.go` `Client` | `src/pushclient.rs` | one signed POST per node, retry classification (transport, 429, 5xx), shared `RawValue` payload |
| `durable/redrive.go`, `cmd/outbox-redrive` | `src/redrive.rs`, `src/bin/outbox-redrive.rs` | classify (undecodable / expired after 24 h / live), end-offset snapshot instead of an idle timeout, 500-recipient pipelined chunks, `would_write` dry-run report, exit codes |
| `contract/score.go` | `src/contract.rs` (`parse_rfc3339_ms`, `epoch_ms`, `format_rfc3339_ms`) | RFC 3339 parse without a date-time crate (D-C1 stays open) |
| `metrics/metrics.go` (routed path) | `src/metrics.rs` | `ws_fanout_*`, `ws_route_*`, `ws_push_*`, `ws_stage_*`, `ws_fanout_parked_recipients_total`, `ws_fanout_parking_enabled`, ...; recorder installed by `ws_metrics::install_recorder` |
| `cmd/delivery-svc` | `src/bin/delivery-svc.rs`, `src/delivery.rs` | `WS_FANOUT_PARK_TOPIC` (unset = `ws.fanout.parked.v1`, empty = disabled), `WS_FANOUT_PARK_AFTER_S`, startup topic check (missing topic is fatal), SIGTERM handling, Redis limits sized for pipelines (5 s, not the 250 ms guard SLO) |
| `bliss-redis` | `append_outbox_pipeline`, `zrangebyscore_pipeline`, `get_pipeline`, `RedisError::is_rejected` | one-round-trip pipelines with per-key error attribution (`ignore_errors`, verified against redis 1.8.2 sources) |

### Bugs in the earlier Rust delivery-svc found by this comparison (all fixed in source)

1. **Routing read used a 30 s presence window; Go uses 120 s.** A live socket heartbeats every 45 s, so connected users were routed as offline roughly a third of the time and got the event only on reconnect.
2. **Outbox score was the wall clock, not the event's `occurredAt`.** Replay cursors are `Date.parse(occurredAt)`, so any delivery lag could skip or duplicate events on replay.
3. **Clustered outbox key had no `{userId}` hash tag**, so a clustered deployment would have written keys the gateway never reads.
4. **`message.created` did not go to the sender** (their other devices never saw it); `message.forwarded`, `message.deleted`, `message.reaction`, `mail.delivered` and `call.waiting` used the wrong recipient fields; a withdrawn task with a roster ignored it; `user.theme_prefs_changed` was not routed; any `call.*` type was routed.
5. **A push refusal failed and re-read the whole batch.** In Go a failed push is never an error (the event is already durable); retrying stalled the partition behind one restarting pod.
6. No parking (an unwritable recipient would pin the partition for ever), no per-attempt timeouts, no routing give-up, no stuck gauge, batch-level commit, first start at the start of the topics, one outbox write per recipient per round trip, no SIGTERM handling.
7. `outbox-redrive`: no 24 h expiry, an idle-timeout stop condition, weaker record validation, required the topic env var, one write per recipient, different report.

### Not ported / known differences

* **Broadcast fan-out mode** (`internal/fanout/*`, `WS_FANOUT_MODE=broadcast`, per-pod consumer groups, background persister) is not implemented: only the routed mode delivery-svc runs.
* Park classification recognises `WRONGTYPE` only (Go also treats a generic `ERR ` reply as a refusal); parks less, never more.
* `ws_route_stuck_seconds` is updated on each retry (at most every 5 s), not computed at scrape time.
* The delivered body is not HTML-escaped inside re-encoded objects (Go's `json.Marshal` escapes `<>&`); same JSON value.
* OpenTelemetry consumer spans and `traceparent` propagation are not ported (workspace-wide, D-I8).
* The gateway side (signalling, presence transitions, token renewal, node registry, the rest of the Go server) is tracked in the previous section, not here.

### Validation still owed (nothing below has been run)

Compile/clippy/unit tests; a Redis-backed test of `persist` partial failure (a WRONGTYPE key), `dispatch` and the pipelines; a real-Kafka test of serial commit-after-durable, rebalance, outage recovery, parking and redrive; a Go-vs-Rust differential on the same recorded events (recipient sets, outbox members, scores, pushed bodies); a Go-signed/Rust-verified and Rust-signed/Go-verified push round trip.

## Broadcast mode, revoke consumer and helpers, 2026-11-23 (source only; never compiled or run)

Written by the delivery-svc session (new files only; nothing in the other session's files was changed). **Uncompiled
and untested.**

| Go source | Rust | What it is |
|---|---|---|
| `fanout/fanout.go`, `fanout/persist.go` | `src/fanout.rs` | **Broadcast fan-out, the Go gateway's DEFAULT mode** (`WS_FANOUT_MODE` unset): per-pod stable consumer group (`WS_BROADCAST_GROUP_ID` else `ws-gateway-<hostname>`, refuse to start without one), live push before any Redis write, 8 writer tasks with a 2 s inline budget and 2 quick attempts, deferral to a retrier when the store is down, out-of-order completion with contiguous-prefix commits, pause at 5,000 uncommittable records, parking as in routed mode, re-push to recipients who were offline once a deferred write lands, `ws_fanout_*` metrics (backlog/oldest-age refreshed each second rather than at scrape time) |
| `durable/tracker.go` | `src/commit_tracker.rs` | `begin` / `finish` (returns the commit for the finished contiguous prefix) / `outstanding` / `wait_below` |
| `durable/retrier.go` | `src/retrier.rs` | generic deferred-job pool: due-job selection, per-job jittered backoff, timeout per attempt, stats including in-flight jobs |
| `revoke/consumer.go` | `src/revoke.rs` | `session.revoked` consumer, per-node group `ws-gateway-session-revoke-<nodeId>` at the topic tip, `ws_session_revoke_*` counters; closes sockets through the `SessionCloser` trait |
| `blocklist/blocklist.go` | `src/blocklist.rs` | `GET /internal/calls/blocked` client (2 s, token header, errors are errors) |
| `ttlcache/ttlcache.go` | `src/ttlcache.rs` | bounded TTL cache (prune expired, then drop all) |
| `store/outbox.go` (shared) | `router.rs::OutboxWriter` | the chunked, pipelined outbox write now shared by routed delivery and broadcast mode |

**Needed from the gateway side (not done here, owned by the gateway-port session):**
* the bin must start `Fanout::spawn` in broadcast mode (the default) or run nothing in routed mode, and must read `WS_FANOUT_MODE` / `WS_ADVERTISE_ADDR` (Go) — the current bin reads `WS_NODE_ADDRESS` and registers the node unconditionally, and has no mode switch;
* `Hub` has no way to close one connection, so it cannot implement `revoke::SessionCloser` yet (a connection is only an outbound queue);
* `Hub` implements `fanout::LiveHub` via `deliver_to_user`, whose Rust semantics (shed a full queue and drop the connection) should be compared with Go's `hub.Fanout`.

**Still not ported anywhere:** nothing of `internal/server`'s socket loop is verified against Go beyond what the gateway-port session documents above.


## Bin wiring of broadcast mode and revocation, 2026-11-23 (source only)

`bin/ws-gateway.rs` now follows Go's `WS_FANOUT_MODE`: `broadcast` is the DEFAULT (also for any unrecognised value),
and starts `fanout::Fanout` under `WS_BROADCAST_GROUP_ID` or `ws-gateway-<hostname>` (refusing to start with
neither, with the Go warning that a hostname group is not stable across a Deployment rollout), with replay-outbox
parking from `WS_FANOUT_PARK_TOPIC` / `WS_FANOUT_PARK_AFTER_S` and the startup topic check; `routed` starts no
consumer and requires `WS_ADVERTISE_ADDR`. The node address is `WS_ADVERTISE_ADDR` (the earlier `WS_NODE_ADDRESS` is
still accepted) and registration happens whenever one is set. The revoke consumer runs in every mode; the hub has a
per-connection close signal (`Connection::close`, `Hub::close_session_connections`) and the socket loop closes with
1008 "session revoked". Not ported: Go's `normalizeAddr` of the advertise address; the production refusal stays.


## Token renewal, 2026-11-23 (source only)

`src/renew.rs` (pure decisions, unit tests) and the socket loop: `token.refresh.required` nudges on the ping tick
(at most 3 per expiry, from `exp - lead`, lead = `WS_TOKEN_RENEW_LEAD_SECONDS` default 60, floored at two ping
intervals, 0 = off), the expiry close (`token expired`), the per-tick authorization-version re-check (a stale or
unverifiable holder is closed with `authorization changed`), and `auth.renew`: the replacement must verify exactly
as a handshake token, name the same user and (when the socket has one) the same session, and not expire earlier;
identity/session/authorization failures send `auth.renew_failed` and close, others keep the socket. A membership
change re-registers or withdraws presence for the added/removed orgs. Metrics: `ws_token_renew_requests_total`,
`ws_token_renewals_total{result}`, `ws_token_expiry_closes_total`, `ws_authz_closes_total{reason}`,
`ws_token_renew_lead_seconds`. Deviations: `auth.renew` runs in the read loop, not an ordered worker; the
`authz:changed` announcement watcher (the fast path) is not ported, so the per-tick check is the only authz
re-check; nudge timing is whole seconds. Still missing: presence transition broadcasts, signalling/call relay,
gateway-to-gateway peer push.

## Presence transitions, 2026-11-23 (source only)

`src/presence_service.rs`: `presence.online` / `presence.offline` broadcast batched per org (200 ms window, later
transitions of a user coalesced, 5,000-entry cap that flushes at once, one delivery per org at a time), the cached
`presence.snapshot` for a hello (300 ms TTL, concurrent hellos share one read, any local transition invalidates it),
and the offline grace (5 s: a person whose last socket closed stays shown online, a newer departure replaces the
pending one, shutdown runs the waiting decisions at once). Config: `WS_PRESENCE_BATCH_MS`,
`WS_PRESENCE_SNAPSHOT_TTL_MS`, `WS_PRESENCE_OFFLINE_GRACE_MS`. Socket cleanup now withdraws the per-connection entry
immediately and decides the org-level offline after the grace (the earlier wiring removed it at once, so every
reload flapped); a membership change on renewal registers/withdraws the added/removed orgs; graceful shutdown waits
(max 10 s) for socket cleanups, then forces the waiting offline decisions and flushes the batches. Metrics:
`ws_presence_offline_total{outcome}`, `ws_presence_transitions_total{outcome}`, `ws_presence_event_recipients`,
`ws_presence_snapshot_reads_total{result}`.

**Deviation that matters with more than one gateway node:** Go hands the audience to `push.Fanout`, which also pushes
to other nodes; here delivery is to sockets on THIS node only (`Hub::deliver_to_user`). Gateway-to-gateway peer push
(`push/fanout.go`, `store/noderegistry.go` lookups, the `gateway-peer` signed caller) is not ported, so a transition
reaches only members connected to the node that saw it until clients' own 20 s `/presence` poll. The hello snapshot
reads Redis and covers every node. Still missing: signalling/call relay, peer push, the `authz:changed` watcher,
blocklist wiring, hello in an ordered worker, the remaining `ws_*` series.

## Peer push, signalling, authorization watcher, ordered worker, metrics (2026-11-23, source only)

Written by the gateway-port session; **never compiled or run**. Corrections to earlier notes in this file: the
"gateway-to-gateway peer push", "signalling and call relay", "`authz:changed` watcher" and "hello/renewal in an
ordered worker" items listed as missing are now written. Items NOT done are listed at the end.

| Go | Rust | Notes |
|---|---|---|
| `push/fanout.go`, `transport.go`, `store/noderegistry.go` | `src/peer.rs` | local first, then ONE signed `{"broadcast":{...}}` push per remote node (role `ws-gateway-peer`, body-bound Ed25519 JWT, 16 in parallel), node addresses cached 10 s and forgotten on a failed push, unreachable = unroutable not failure, user with sockets on two peers counted once. Presence transitions go through it, so they now reach members on every node. **No unsigned fallback**: a node that advertises `WS_ADVERTISE_ADDR` without `WS_GATEWAY_PUSH_SIGNING_KEY` refuses to start unless `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` is set (the Go gateway only logs an error there) |
| `signal/*`, `server/signalframes.go`, `relay_fields.go` | `src/signalling.rs` | rtc.offer/answer/ice/cancel, typing, call.invite/accept/decline/cancel/end exactly as Go relays them (no new types): server-stamped `fromUserId`, same-org FRESH presence gate (cached 3 s, positives only), block check (cached 5 s; an invite always asks the authority and an unverifiable check is "unreachable"), 200 frames/s limiter with `rtc.rate_limited`, `rtc.peer.unreachable` replies, `call.resolved` echo to the sender's other devices, field-length bounds. Dispatcher is generic over presence/block/delivery traits and unit-tested with fakes |
| `Guard.Watch` / `WatchOrgs` (`shared/authzver`) | `src/authz_watch.rs`, `bliss-redis::subscribe`, `Hub::close_user_below/close_org` | **Redis pub/sub** channels `authz:changed` (`<user>:<version>`) and `orgsusp:changed` (`<org>:1|0`), NOT Kafka (the brief said Kafka; the legacy contract is Redis). Closes a user's connections holding an OLDER authorization version (idempotent: a renewed connection is untouched) and every connection of a suspended org; reconnect with backoff; the per-ping re-check is the backstop. `ws_authz_announcement_closes_total` |
| `frames.go` worker, `renew.go` | `bin/ws-gateway.rs` worker | one ordered worker per connection runs hello, `auth.renew` and relay frames one at a time (queue bounded 32 frames / 256 KiB, one pending hello and one pending renew, per-frame deadline 30 s / 8 s / 5 s); the read loop only validates and queues so pings are answered during a slow dependency (audit F-13); session state is swapped wholesale and read through snapshots; the worker is stopped and awaited BEFORE presence is withdrawn |
| metrics | `ws_metrics.rs` | added `ws_node_fanout_*`, `ws_connections_shed_total`, `ws_send_buffer_depth`, `ws_replay_truncated_total`, `ws_redis_ops_total` / `ws_redis_op_duration_seconds` for presence, node-registry and outbox operations (the WSGatewayRedisSlow alert reads the latter by name), per-user connection rejection reason, `ws_connections` from the first scrape |

Delivery/redrive review: `redrive.rs` and `bin/outbox-redrive.rs` were compared with `durable/redrive.go` and
`cmd/outbox-redrive`: decode/expiry (`> max_age`, recipients counted before the expiry check), 500-recipient chunks,
`would_write` in a dry run, read bounded to the end offsets observed at start, `--max`, exit 2 for configuration
and 1 for failed writes all match; no missing functionality found. delivery-svc routing/parking is the other
session's rewrite (see its section).

**Still missing in ws-gateway** (not started or deliberately open): `ws_fanout_*`/`ws_push_*` series are the
delivery path's, owned by the other session; the Go `normalizeAddr` of the advertise address; Go keeps a legacy
client's socket open when the replay read fails (here it is closed); a `message.ack` id is not re-validated beyond
length; the offline-grace and batching windows use a spawned timer per org (Go: `time.AfterFunc`) with the same
semantics but no shutdown test. Every item above also lacks compilation, tests and a Go/Rust differential, so
ws-gateway stays **source implemented only**, not complete, and keeps its production refusal.

## Gateway parity gap closure, 2026-11-23 implementation phase (working copy; source only, never compiled)

Closed in `rust-services/ws-gateway` (gateway side), each from a read of the Go source:

| Gap | Go reference | Rust change |
|---|---|---|
| A legacy client whose replay READ fails was disconnected | `server/replay.go` `failReplay(closeLegacy=false)` for the Redis read (a failed HYDRATE still closes) | `replay_inner`: returns `Ok` (socket stays open, no `replay.done`), outcome counted `unavailable`; modern clients still get `replay.failed` with `retryAfterMs` |
| Advertise address not normalised | `config.go normalizeAddr` | `peer::normalize_addr` (adds `http://` unless the lower-case scheme is present, trims ALL trailing slashes; empty stays empty), applied to `WS_ADVERTISE_ADDR`/`WS_NODE_ADDRESS`, with tests |
| No `X-Request-Id`, security-header or CORS middleware | `server/requestid.go`, `origin.go cors`, `server.go Handler` chain | `request_id_layer` (honour up to 128 bytes else mint a UUID, echo), `security_headers_layer` (six headers incl. `Content-Security-Policy: default-src 'none'; frame-ancestors 'none'`, set only if absent), `cors_layer` (allowed origin echoed with credentials, any `OPTIONS` answered 204); metrics layer kept INNERMOST as in Go (no auth middleware exists to hide 401s; a preflight is not counted) |
| `/healthz` and `/readyz` bodies | `server/health.go` | `/healthz` returns `IMAGE_TAG` (default `dev`) as `version`; `/readyz` pings Redis with a 3 s timeout, 200 `ready` or 503 `not ready` as plain text, and no longer depends on the internal token |
| `REDIS_CA_CERT` / `REDIS_TLS_SKIP_VERIFY` ignored | `store/store.go New` | `bliss_redis::TlsOptions` + `Redis::open_with_tls` (PEM roots added; insecure for testing only); manifest gains the `tls-rustls-insecure` feature. API written against `redis` 1.x without a compiler: **unverified** |

Open gaps that remain on the gateway side (not closable by source reading alone):

* **Redis Cluster**: `bliss-redis` is a single multiplexed connection. A multi-node `REDIS_CLUSTER_URLS` is now **refused at startup** with an explicit message rather than failing on the first command. A cluster client needs the `redis` crate's `cluster-async` feature (new transitive crates, so a dev-host build to update `Cargo.lock`) and the pipelines/Lua scripts to be made slot-aware (the cluster variants of the presence scripts exist).
* **HTTP server timeouts** (`ReadHeaderTimeout 10 s`, `ReadTimeout`/`WriteTimeout 15 s`, `IdleTimeout 60 s`, hijack buffer sizing): `axum::serve` does not expose them; they need a hyper-util connection builder wrapper.
* **OpenTelemetry** (`tracing.Init`, `OTEL_EXPORTER_OTLP_ENDPOINT`, Kafka header carriers): no OpenTelemetry crate is in the lock; tracked with the workspace-wide tracing item (D-I8).
* Recoverer middleware (panic to 500): a panic in an axum handler aborts only that connection's task, but no 500 is written.


---

## Merged record: delivery-svc / outbox-redrive independent audit (inventory entries 15 and 16)

> **Former file:** `docs/migration/rust/delivery-svc-audit.md` (last modified 2026-11-25, SHA-256 `f7c711030ed0bdf6…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Scope: the Rust files in `rust-services/ws-gateway/src/` that implement delivery-svc and outbox-redrive, compared with
the complete Go implementation (`services/ws-gateway/{cmd/delivery-svc,cmd/outbox-redrive,internal/router,internal/durable,
internal/fanout,internal/push,internal/store,internal/contract,internal/metrics,internal/config}`).

**Nothing here was compiled, run or tested.** Every "fixed" below means "changed in source to match the Go reference";
none of it has been built (no cargo, docker, Redis or Kafka in this phase). Statements of equivalence are "intended to
match `file:line`".

Severity: H = data loss / outage / does not start; M = divergence an operator or dual-run would notice; L = cosmetic or edge.

### Findings

| # | Finding | Go reference | Rust location | Sev | Status |
|---|---|---|---|---|---|
| 1 | `delivery-svc` installed NO tracing subscriber, so every `tracing::error!/warn!` (parked-for-redrive record, retry trail, push failures) was discarded. Go logs JSON at `LOG_LEVEL`. | `cmd/delivery-svc/main.go:54-58` | `bin/delivery-svc.rs` `run`/`log_filter` | H | fixed |
| 2 | `ws_route_stuck_seconds` was a `set()` made only when a retry failed (gauge stale for up to a 5 s call, not climbing while a call hangs). Go reads it at scrape time. Persist and route stages also overwrote each other's start time (Go keeps the first via CompareAndSwap). | `internal/router/consumer.go:97-99,140,168,254-259`, `metrics.go:706-721` | `route_consumer.rs` `mark_stuck`, `stuck_seconds`, 1 s ticker in `spawn` | M | fixed |
| 3 | `StuckTracker::on_commit` ran after EVERY record, resetting `kafka_consumer_oldest_inflight_event_age_seconds` to 0 while later records of the batch (possibly the stuck one) were still in flight, blinding the generic stuck-consumer alert. | n/a (Rust-only generic alert) | `route_consumer.rs` `run_connected` (progress via `on_batch_fetched(&batch[i+1..])`, `on_commit` at batch end) | M | fixed |
| 4 | Stripped payload bytes differed from Go: Go's `json.Marshal(map[string]RawMessage)` compacts each value and HTML-escapes `<`,`>`,`&`,U+2028/9. The outbox member is the ZSET identity, so a dual run (Go and Rust writing the same event) would create two entries per event; the old doc called it "harmless". | `contract/payload.go:61-83` | `contract.rs` `go_compact`, `delivery_payload` | M | fixed |
| 5 | `Delivery` derived `Serialize` over `Arc<RawValue>`, which needs serde's `rc` feature (not enabled anywhere in the workspace): a probable compile error. | `push/push.go:105-110` | `pushclient.rs` `serialize_shared_payload` | M | fixed (compile unverified) |
| 6 | A parked record with invalid base64 in `outbox` decoded as an EMPTY member (`unwrap_or_default`) and `outbox-redrive --apply` would have written an empty string into every recipient's outbox. Go refuses it at JSON decode (undecodable, kept in the topic). | `durable/park.go:205-224` | `park.rs` `decode` | H (redrive) | fixed |
| 7 | `outbox-redrive` accepted only `--apply`; the runbook and Go usage say `-apply`, `-max N`, `-topic X` (Go `flag` takes either dash). clap would read `-apply` as `-a -p -p -l -y` and fail. | `cmd/outbox-redrive/main.go:2-18`, `infra/observability/.../gateway.yml:348` | `bin/outbox-redrive.rs` `normalize_args` | M | fixed |
| 8 | `outbox-redrive` with a mistyped `-topic`: the broker's topic-level error was ignored, producing a successful empty run (`records=0`, exit 0). Go: `ReadPartitions` error, exit 2. | `durable/redrive.go:131-137`, `main.go:59-62` | `bin/outbox-redrive.rs` (`topic_metadata.error()`) | M | fixed |
| 9 | Both binaries read an invented `REDIS_CLUSTER_URLS` (switched key hash-tagging on while still using a single-node client, so keys would be named `{id}` on a non-cluster Redis and never match the gateway's). Go: several comma-separated URLs in `REDIS_URL` = cluster. | `store/store.go:53-107`, `config.go:225` | `delivery.rs` `redis_url_from_env`, both bins | M | fixed (cluster refused loudly; real support needs a shared-crate cluster client, REQUESTS.md) |
| 10 | Startup topic check treated ANY topic-level metadata error (e.g. leader election) as "topic missing" and aborted startup. Go aborts only on UnknownTopicOrPartition, warns otherwise. | `durable/park.go:130-157`, `startup.go:33-45` | `delivery.rs` `check_park_topic` | M | fixed |
| 11 | `/readyz` returned JSON with no 3 s bound; Go is a 3 s Ping and plain `ready` / `not ready` (503). No startup Redis ping warning; Kafka protocol not logged. | `cmd/delivery-svc/main.go:73-76,100-108,119-127` | `bin/delivery-svc.rs` | L | fixed |
| 12 | `ws_redis_op_duration_seconds{purpose}` children not pre-created (Go does; a labelled family with no child exports nothing, so `WSGatewayRedisSlow` evaluates empty until the first op). | `metrics.go:888-899` | `metrics.rs` `init` | M | fixed |
| 13 | `ws_redis_ops_total{purpose="outbox",result}` counted a partially failed pipeline as `ok`; Go's `observe` sees the returned `OutboxError`. | `store/outbox.go:94-101,121` | `router.rs` `write_chunk` | L | fixed |
| 14 | Node-address cache refused to insert when full of live entries (new nodes never cached); Go prunes expired then drops everything. | `ttlcache/ttlcache.go:84-98` | `router.rs` `AddrCache::put` | L | fixed |
| 15 | `null` element in `members` (Go decodes to `""`, dedupe drops) was a parse error, so the whole event was skipped as unparseable. | `contract/contract.go` (`[]string`), `router.go:171` | `contract.rs` `nullable_strings` | L | fixed |
| 16 | Commit per record: one OffsetCommit request per event. Go's `CommitInterval` (1 s) batches them. Now the highest finished offset per partition is flushed at most once a second, at batch end and on shutdown. | `consumer.go:84-97`, `Run` | `route_consumer.rs` `flush_commits` | L | fixed |
| 17 | Broadcast fan-out (`fanout.rs`): after a Kafka read error `run_connected` awaited helper tasks (retrier workers, gauge ticker) that only stopped on PROCESS shutdown, so the consumer hung forever instead of reconnecting. | `fanout.go:197-228` (reader loop continues after 1 s) | `fanout.rs` `run_connected` (per-connection stop channel) | H (broadcast mode) | fixed |
| 18 | `fanout.rs` retrier wrapped persist AND parking in one 5 s timeout; Go bounds only the Redis write (5 s) and parking has its own 15 s. A slow produce was always cut off. | `persist.go:46-77`, `retrier.go` `AttemptTimeout` | `fanout.rs` `RetryHandler::attempt`, `Retrier::new` | L | fixed |
| 19 | rdkafka enforces `max.poll.interval.ms` (default 5 min) and the serial loop does not poll while a record is retried, so a Redis outage over 5 min makes the consumer leave and rejoin the group (kafka-go heartbeats independently). No loss (record uncommitted) but rebalance churn. | `consumer.go:Run` | `route_consumer.rs` (documented) | M | open: needs a `bliss-kafka` consumer knob (REQUESTS.md) |
| 20 | Refusal classification is narrower: only WRONGTYPE counts as "rejected"; Go also counts a generic `ERR ` reply (except max-clients/OOM). Parks LESS, never more. | `durable/classify.go:44-66` | `bliss_redis::RedisError::is_rejected` (shared) | L | open: REQUESTS.md |
| 21 | No OpenTelemetry consumer spans / trace propagation. | `consumer.go:Run`, `tracing/` | `route_consumer.rs`, `fanout.rs` | L | open (documented) |
| 22 | No HTTP server timeouts on the health/metrics listener (Go: 10/15/15/60 s) and no Go runtime/process collectors (`go_*`, `process_*`). | `cmd/delivery-svc/main.go:129-141` | `bin/delivery-svc.rs` | L | open |
| 23 | `kafka_consumer_oldest_inflight_event_age_seconds` is only recomputed when a batch is fetched or a record finishes, so while one record is stuck it does not keep climbing. Go delivery-svc relies on `ws_route_stuck_seconds` (finding 2) instead; the alert named in `gateway.yml` reads that. | n/a | `bliss_kafka::stuck` (shared) | L | open |
| 24 | Event JSON keys: Go `encoding/json` matches struct fields case-insensitively; serde is exact-case. Producers emit exact names, so no known impact. A top-level JSON `null` is "no recipients, no metric" in Go and "unparseable" in Rust. | `router.go:Prepare` | `contract.rs` `Event` | L | accepted |
| 25 | A per-node push batch carries one payload copy per recipient on that node and the gateway rejects > 8 MiB / > 50,000 recipients (permanently). Same in Go (no splitting); recipients still get the event from the replay outbox. | `push/push.go:70-80`, `router.go:groupByNode` | `router.rs` `group_by_node` | L | inherited, not changed |
| 26 | `deploy/docker-compose.redrive.yml` starts delivery-svc without `WS_GATEWAY_PUSH_SIGNING_KEY` or `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH`, which the binary refuses (as Go does). Not in my file set. | `cmd/delivery-svc/main.go:94-103` | `deploy/docker-compose.redrive.yml` | L | open: REQUESTS.md |
| 27 | `tests/redis.rs` covered only the old Lua `append_outbox`; the pipelined paths routed delivery and redrive use had no test. Added an `#[ignore]`d test (partial WRONGTYPE failure, idempotence, 100-entry trim, 120 s stale window, GET pipeline). | n/a | `tests/redis.rs` | L | fixed (unexecuted) |

### Verified equal (read side by side, no change needed)

* Topic list, consumer group `delivery-svc`, `latest` start for a new group, manual commit after durable (`contract.go:11-17`,
  `consumer.go:56,91`, `route_consumer.rs`).
* Recipient routing table for every event type (`contract.go` `RecipientsOf`), `dedupe`, compact `message.created` record
  (0x01 + two UUIDs; same UUID syntaxes), score from `occurredAt` with wall-clock fallback.
* Outbox write: key `outbox:user:<id>` (cluster tag when clustered), `ZADD` / `ZREMRANGEBYRANK 0 -101` / `EXPIRE 86400`, 500-recipient
  chunks, 4 in parallel, exact owed set, refusal-run tracking, `ws_fanout_outbox_writes_total` split (`outbox.go`, `router.go:Persist`).
  (The "100 entries / 24 h" numbers are `maxReplayHard` / `outboxTTL`; chunk size is 500.)
* Routing lookup: `presence:u:<id>` ZRANGEBYSCORE from now-120 s, node id before the first `:`, distinct and non-empty; node address cache 10 s / 4096,
  misses not cached, forget on push failure; `ws_route_cache_total{cache="node_addr"}`.
* Async push: per-node bounded queue (128), 256 workers, 30 s idle retirement, 3 attempts with 100 ms to 1 s jitter, retry only on transport / 429 / 5xx,
  shed and node-expired counters, `ws_push_*` labels.
* Retry/give-up: persist retried until durable or parked; routing lookup abandoned after 30 s (`ws_route_abandoned_total`); 5 s attempt timeouts;
  healthy window 3 s; park policy (3 refusals, or 15 min only while Redis serves other writes); `WS_FANOUT_PARK_AFTER_S`; empty vs unset `WS_FANOUT_PARK_TOPIC`.
* Parked record JSON: `v`, `parkedAt`, `reason`, `attempts`, `topic`, `partition`, `offset`, `eventId`, `type`, `scoreMs`, std-base64 `outbox`, `recipients`; 2000 recipients per
  record, 900 KiB cap, key = eventId (else `topic/partition/offset`). `parkedAt` is millisecond precision (valid RFC 3339; Go writes nanoseconds).
* Signed push: `X-Internal-Token`, `X-Internal-Caller: delivery-svc`, Ed25519 JWT (`iss ws-gateway`, `aud ws-gateway-internal-push`, `sub` role, `jti`, `iat`, `exp` +30 s,
  `bh` = base64url SHA-256 of the exact body); legacy form only with `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH`; startup refusals for missing token / key.
* Metric names, label sets, bucket arrays (`ws_metrics.rs` `install_recorder`), pre-initialised series, parking gauge 0/1.
* Redrive: version/empty validation, `> 24 h` expiry on `scoreMs` (recipients still counted), 500 chunks, dry-run `would_write` line, `--max` before reading, end-offset-bounded
  read from the earliest offset, no consumer group commit, exit 0 / 1 (write failures, read error) / 2 (config), stats printed even on failure.

### Not covered by this audit

`hydrate.rs`, the gateway side of `/internal/push`, presence, and all other lead-owned files (see `REQUESTS.md`). Nothing was compiled; the first build may
surface errors in any file touched here.
