# delivery-svc / outbox-redrive independent audit (inventory entries 15 and 16)

Scope: the Rust files in `rust-services/ws-gateway/src/` that implement delivery-svc and outbox-redrive, compared with
the complete Go implementation (`services/ws-gateway/{cmd/delivery-svc,cmd/outbox-redrive,internal/router,internal/durable,
internal/fanout,internal/push,internal/store,internal/contract,internal/metrics,internal/config}`).

**Nothing here was compiled, run or tested.** Every "fixed" below means "changed in source to match the Go reference";
none of it has been built (no cargo, docker, Redis or Kafka in this phase). Statements of equivalence are "intended to
match `file:line`".

Severity: H = data loss / outage / does not start; M = divergence an operator or dual-run would notice; L = cosmetic or edge.

## Findings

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

## Verified equal (read side by side, no change needed)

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

## Not covered by this audit

`hydrate.rs`, the gateway side of `/internal/push`, presence, and all other lead-owned files (see `REQUESTS.md`). Nothing was compiled; the first build may
surface errors in any file touched here.
