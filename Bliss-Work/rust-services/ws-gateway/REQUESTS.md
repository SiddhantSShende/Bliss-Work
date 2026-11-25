# ws-gateway (delivery-svc / outbox-redrive audit) requests

## LOCK-EDITS

None. No dependency was added or removed in `rust-services/ws-gateway/Cargo.toml`. (The fixes use `tracing-subscriber`, `rdkafka`,
`base64`, `serde`, `serde_json` already declared there.)

## SHARED-CRATE-REQUESTS

1. `bliss-kafka` `Consumer`: expose consumer-config overrides (at least `max.poll.interval.ms`, e.g. a constructor taking extra
   `(key, value)` pairs). delivery-svc retries one record for as long as a Redis outage lasts without polling, and rdkafka's default
   5 min `max.poll.interval.ms` evicts it from the group (kafka-go heartbeats independently). Audit finding 19.
2. `bliss-redis`: a Redis Cluster client (Go builds a `ClusterClient` from several comma-separated `REDIS_URL`s; keys are hash-tagged only then).
   Until then delivery-svc and outbox-redrive refuse a comma-separated `REDIS_URL` at startup. Finding 9.
3. `bliss-redis` `RedisError`: carry the error KIND/prefix so `is_rejected` can reproduce Go's classification (WRONGTYPE and generic `ERR `
   except max-clients/OOM; `durable/classify.go:44-66`). Finding 20.
4. `bliss-kafka::stuck`: optional periodic refresh of the in-flight age (it only moves on fetch/commit, so it does not climb while one record is stuck). Finding 23.

## NEW-CRATES-NEEDED

None.

## QUESTIONS

* Interoperability with lead-owned files (nothing changed there by me):
  * `src/bin/ws-gateway.rs` / `gateway.rs`: key hash-tagging must use the same rule as delivery-svc. Rust delivery-svc now always writes UNTAGGED keys
    (no cluster support). If the gateway still reads `REDIS_CLUSTER_URLS` and tags keys, the two disagree on `outbox:user:*`, `presence:u:*`, `node:*`.
  * `src/ws_metrics.rs` `preinit()` is called by delivery-svc and zeroes (`absolute(0)`) gateway series; harmless at startup, but it must stay
    free of anything that panics without a gateway runtime.
  * `src/push.rs` (receiver): the Rust client sends exactly `{"deliveries":[{"userId","payload"}]}` with the payload as embedded JSON, no `broadcast` key.
    Compact-escaped payload bytes (finding 4) are what the gateway will now see; it must treat `payload` as opaque JSON.
  * `src/hydrate.rs`: replay hydration must keep decoding both the 33-byte compact record and the JSON member; the JSON member is now byte-identical to Go's
    (sorted keys, HTML-escaped, compact) when `members` was stripped.
  * `deploy/docker-compose.redrive.yml`: the delivery-svc service needs `WS_GATEWAY_PUSH_SIGNING_KEY` (or `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH=true`), `WS_FANOUT_PARK_TOPIC`
    as wanted, and the gateway needs the matching `WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC`. Finding 26.
  * Runbook `outbox-redrive -apply` now works (single dash accepted); update nothing.
* `fanout.rs` still commits one offset per released watermark (no 1 s pacing like routed mode). Say if broadcast mode must be paced too.
