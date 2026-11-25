//! delivery-svc assembly: wires the routed-delivery pieces together.
//!
//! * [`crate::contract`]: who an event goes to, payload stripping, compact outbox records, replay score;
//! * [`crate::router`]: outbox write, routing lookup, per-node push queues;
//! * [`crate::route_consumer`]: the serial, commit-after-durable Kafka consumer with retry and parking;
//! * [`crate::park`]: parking of owed writes on a Kafka topic;
//! * [`crate::pushclient`]: the signed push to a gateway node.
//!
//! The earlier single-file implementation of this module has been replaced; see `router.rs` for the list of
//! divergences from the Go service it fixed.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::time::Duration;

use bliss_kafka::security::SecurityConfig;
use bliss_redis::Redis;
use tokio::sync::watch;

use crate::park::{DEFAULT_PARK_POLICY, KafkaParker, ParkPolicy};
use crate::push::{CALLER_DELIVERY_SVC, SigningKey};
use crate::pushclient::PushClient;
use crate::route_consumer::{self, Parking, RouteConsumer};
use crate::router::Router;

/// Default `WS_FANOUT_PARK_AFTER_S`.
pub const DEFAULT_PARK_AFTER: Duration = Duration::from_secs(900);

pub struct DeliveryConfig {
    pub brokers: Vec<String>,
    pub security: SecurityConfig,
    pub redis: Arc<Redis>,
    pub redis_clustered: bool,
    pub internal_token: String,
    /// Signs every push (`X-Internal-Push-JWT`, bound to the exact body). `None` is the deprecated
    /// shared-token + self-asserted-header form, which a securely configured gateway refuses.
    pub signing_key: Option<Arc<SigningKey>>,
    /// `WS_FANOUT_PARK_TOPIC`; `None` disables parking.
    pub park_topic: Option<String>,
    /// `WS_FANOUT_PARK_AFTER_S`.
    pub park_after: Duration,
}

/// `WS_FANOUT_PARK_TOPIC`: unset means the default topic, set-but-empty means parking is disabled
/// (Go `parkTopic()`: "Unlike the other settings an explicitly empty value is meaningful").
pub fn park_topic_from_env(value: Option<&str>) -> Option<String> {
    match value.map(str::trim) {
        None => Some("ws.fanout.parked.v1".to_owned()),
        Some("") => None,
        Some(topic) => Some(topic.to_owned()),
    }
}

/// Whether `REDIS_URL` names a Redis Cluster (several comma-separated URLs; Go builds a `ClusterClient`).
/// The shared `bliss-redis` client is single-node only, so a cluster URL is refused at startup rather than
/// being half-honoured (hash-tagged key names on a client that does not follow MOVED).
pub fn redis_url_from_env(value: Option<&str>) -> Result<String, String> {
    let url = value
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .unwrap_or("redis://redis:6379/0");
    if url.contains(',') {
        return Err(
            "REDIS_URL lists several URLs (Redis Cluster); the Rust build has no cluster client yet \
             (REQUESTS.md: SHARED-CRATE-REQUESTS)"
                .to_owned(),
        );
    }
    Ok(url.to_owned())
}

#[derive(Debug)]
pub enum TopicCheck {
    /// The broker answered and the topic does not exist: a configuration error that would otherwise surface
    /// only when the first park is attempted, hours or days after a deploy.
    Missing,
    /// The broker could not be asked, which says nothing about the topic (the consumer's own connection
    /// reports that loudly anyway).
    Unverified(String),
}

/// Whether the parked topic exists (`durable.CheckTopic`).
pub async fn check_park_topic(
    brokers: &[String],
    security: &SecurityConfig,
    topic: &str,
) -> Result<(), TopicCheck> {
    use rdkafka::consumer::{BaseConsumer, Consumer};

    let mut config = rdkafka::ClientConfig::new();
    config.set("bootstrap.servers", brokers.join(","));
    security.apply_to(&mut config);
    let topic = topic.to_owned();
    // Metadata calls block; keep them off the async workers.
    tokio::task::spawn_blocking(move || {
        let consumer: BaseConsumer = config
            .create()
            .map_err(|error| TopicCheck::Unverified(error.to_string()))?;
        let metadata = consumer
            .fetch_metadata(Some(&topic), Duration::from_secs(10))
            .map_err(|error| TopicCheck::Unverified(error.to_string()))?;
        match metadata.topics().iter().find(|item| item.name() == topic) {
            None => Err(TopicCheck::Missing),
            Some(found) => match found.error() {
                // Only "the broker answered and the topic is not there" is a configuration error; any other
                // topic error (leader election in progress, ...) says nothing about whether it exists
                // (Go: only `kafka.UnknownTopicOrPartition` is ErrTopicMissing).
                Some(code)
                    if rdkafka::error::RDKafkaErrorCode::from(code)
                        == rdkafka::error::RDKafkaErrorCode::UnknownTopicOrPartition =>
                {
                    Err(TopicCheck::Missing)
                }
                Some(code) => Err(TopicCheck::Unverified(format!(
                    "topic metadata error: {code:?}"
                ))),
                None if found.partitions().is_empty() => Err(TopicCheck::Missing),
                None => Ok(()),
            },
        }
    })
    .await
    .map_err(|error| TopicCheck::Unverified(error.to_string()))?
}

/// Build the router and start the consumer.
pub fn spawn_delivery(
    config: DeliveryConfig,
    shutdown: watch::Receiver<bool>,
) -> Result<tokio::task::JoinHandle<()>, String> {
    crate::metrics::init();
    let pusher = Arc::new(PushClient::new(
        config.internal_token,
        CALLER_DELIVERY_SVC,
        config.signing_key,
    )?);
    let router = Router::new(
        config.redis,
        config.redis_clustered,
        pusher,
        shutdown.clone(),
    );
    let parking = config.park_topic.map(|topic| Parking {
        parker: KafkaParker::new(config.brokers.clone(), topic, config.security.clone()),
        policy: ParkPolicy {
            rejected_attempts: DEFAULT_PARK_POLICY.rejected_attempts,
            after: config.park_after,
        },
    });
    let consumer = Arc::new(RouteConsumer::new(router, parking));
    Ok(route_consumer::spawn(
        consumer,
        config.brokers,
        config.security,
        shutdown,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_park_topic_env_distinguishes_unset_from_empty() {
        assert_eq!(
            park_topic_from_env(None).as_deref(),
            Some("ws.fanout.parked.v1")
        );
        assert_eq!(park_topic_from_env(Some("")), None);
        assert_eq!(park_topic_from_env(Some("  ")), None);
        assert_eq!(
            park_topic_from_env(Some("custom")).as_deref(),
            Some("custom")
        );
    }

    #[test]
    fn a_cluster_url_is_refused_and_unset_defaults_like_go() {
        assert_eq!(redis_url_from_env(None).unwrap(), "redis://redis:6379/0");
        assert_eq!(
            redis_url_from_env(Some("redis://r:6379/1")).unwrap(),
            "redis://r:6379/1"
        );
        assert!(redis_url_from_env(Some("redis://a:1,redis://b:1")).is_err());
    }
}
