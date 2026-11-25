//! Broker topic listing (the legacy `brokerTopics`: `ReadPartitions` through the same TLS/SASL dialer the
//! reader uses). Needed by consumers that must not subscribe to a topic the broker does not have: a group
//! subscribed to an absent topic can be handed empty assignments for every topic.

use std::collections::HashSet;
use std::time::Duration;

use rdkafka::consumer::BaseConsumer;
use rdkafka::consumer::Consumer as _;

use crate::security::SecurityConfig;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct TopicsError(String);

/// Every topic the cluster reports (without a metadata-triggered auto-create: all-topics requests never create),
/// failing when no broker answers within `timeout`. Blocking: call it from `spawn_blocking` in async code.
pub fn list_topics(
    brokers: &[String],
    security: &SecurityConfig,
    timeout: Duration,
) -> Result<HashSet<String>, TopicsError> {
    let mut config = rdkafka::ClientConfig::new();
    config
        .set("bootstrap.servers", brokers.join(","))
        .set("client.id", "bliss-topic-probe")
        .set("socket.timeout.ms", "10000");
    security.apply_to(&mut config);
    let client: BaseConsumer = config
        .create()
        .map_err(|error| TopicsError(format!("invalid kafka client configuration: {error}")))?;
    let metadata = client
        .fetch_metadata(None, timeout)
        .map_err(|error| TopicsError(format!("fetch kafka metadata: {error}")))?;
    Ok(metadata
        .topics()
        .iter()
        .filter(|topic| topic.error().is_none())
        .map(|topic| topic.name().to_owned())
        .collect())
}
