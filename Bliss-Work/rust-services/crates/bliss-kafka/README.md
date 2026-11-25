# bliss-kafka

Kafka building blocks with the behaviour of the legacy Go services' client code. The implementation uses **`rust-rdkafka`** (ADR-06), including native producer and consumer-group support.

| Module | What it is | Verified against |
|---|---|---|
| `security` | `KAFKA_SECURITY_PROTOCOL` / `KAFKA_SASL_*` / `KAFKA_SSL_CA_LOCATION` → TLS + SASL config. Same accepted values, refusals and error text as `services/shared/kafkaauth` | the **real legacy relay binary** under 179 environments (70 accepted, 109 refused, identical messages) |
| `partitioner` | segmentio/kafka-go's `Hash` balancer (FNV-1a 32 → `int32` → signed modulo → negate) | the **real kafka-go v0.4.48** over 1,612 keys × 21 partition counts (33,852 placements) |
| `producer` | lazy, `acks=all`, explicit-partition producer; all-or-error batches; bounded send timeout | legacy unit/parity evidence plus a real-broker suite that must be rerun after migration |
| `consumer` | consumer groups, manual offset commit, seek, pause/resume and W3C trace-parent extraction | not yet real-broker verified |

## Why the partitioner is here

Kafka only keeps a key's messages in order if the same key keeps landing on the same partition. The Go services key by hash with kafka-go's balancer; librdkafka's default partitioner is a different hash. A Rust producer must pick the partition itself, and must pick the same one, or an in-flight person's nudges stop being ordered across a rolling cutover.

## Behaviour worth knowing

* **Lazy**: construction never connects; a service starts and serves health with Kafka down (kafka-go's `Writer` does the same).
* **Bounded send timeout**: `DEFAULT_RETRY_DEADLINE` (10 s, `retry_deadline()` to change) bounds acknowledgement, while librdkafka owns its reconnect/retry lifecycle. Broker and authentication failures must be tested through the dedicated real-broker suite.
* **All or an error**: if any partition fails the batch is reported failed (callers re-send; at-least-once, as with kafka-go) and the connection is dropped so the next call re-resolves metadata.
* **No secrets in output**: `SecurityConfig`'s `Debug` prints protocol and mechanism only.
* Compression is not enabled (kafka-go's default is none). Consuming is added with the first consumer (sticky-svc).

## Tests

```
tools/dev/cargo.sh test -p bliss-kafka                       # unit + kafkaauth matrix (no broker)
crates/bliss-kafka/tests/run-broker-tests.sh                 # 9 tests against a throwaway broker
crates/bliss-kafka/tests/gen_kafkaauth_matrix.py CA_DIR OUT  # regenerate the legacy-binary matrix
```

`run-broker-tests.sh` starts a single-node KRaft broker (PLAINTEXT + SASL_PLAINTEXT listeners) on a private `--internal` network, in labelled containers; nothing touches a production container. It proves: 400 messages over 6 partitions all land on the kafka-go partition and keep per-key order; SASL PLAIN, SCRAM-SHA-256 and SCRAM-SHA-512 publish; a wrong password is rejected and writes nothing (all three mechanisms); a plaintext client is refused by the SASL listener; an unreachable broker and an unknown topic fail with an error instead of hanging.

## Not covered yet

TLS (`SSL` / `SASL_SSL`) against a real TLS broker: the configuration is built and its refusals are verified against the legacy binary, but no TLS handshake has been run against a broker (needs a generated CA + keystore; tracked in MIGRATION_STATUS).
