//! Kafka building blocks with the behaviour of the legacy Go services' client code.
//!
//! * [`security`]: the `KAFKA_SECURITY_PROTOCOL` / `KAFKA_SASL_*` / `KAFKA_SSL_CA_LOCATION`
//!   contract of `services/shared/kafkaauth` (same accepted values, same refusals, same messages).
//! * [`partitioner`]: `segmentio/kafka-go`'s `Hash` balancer (FNV-1a 32, signed modulo). The Go
//!   services key messages with it, and Kafka only preserves per-key order if the same key keeps
//!   landing on the same partition, so a Rust producer must choose the same partition itself
//!   (librdkafka's default partitioner is a different hash).
//! * [`producer`]: a lazy, `acks=all`, explicit-partition producer (kafka-go's
//!   `Writer{RequiredAcks: RequireAll}` shape).
//!
//! Consuming (needed by sticky-svc and email-worker) is added with the first consumer.

pub mod consumer;
pub mod partitioner;
pub mod producer;
pub mod retry;
pub mod security;
pub mod stuck;
pub mod topics;
