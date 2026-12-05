//! Kafka producer preserving the legacy kafka-go acknowledgement and partition contracts.
//!
//! Construction is lazy. Records are explicitly assigned the kafka-go Hash partition for
//! the topic's current partition count, preserving per-key ordering during rolling cutovers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rdkafka::message::OwnedHeaders;
use rdkafka::producer::{FutureProducer, FutureRecord, Producer as RdkafkaProducer};
use tokio::sync::RwLock;

use crate::partitioner::Partitioner;
use crate::security::SecurityConfig;

pub const DEFAULT_RETRY_DEADLINE: Duration = Duration::from_secs(10);
const PARTITION_CACHE_TTL: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub key: Vec<u8>,
    pub value: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PublishError(String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub key: String,
    pub value: Vec<u8>,
}

pub struct Producer {
    producer: Option<FutureProducer>,
    config_error: Option<PublishError>,
    topic: String,
    retry_deadline: Duration,
    brokers: Vec<String>,
    security: SecurityConfig,
    client_id: String,
    partitioner: Partitioner,
    partition_cache: Arc<RwLock<Option<(usize, Instant)>>>,
}

impl Producer {
    pub fn new(brokers: Vec<String>, topic: impl Into<String>, security: SecurityConfig) -> Self {
        let mut config = rdkafka::ClientConfig::new();
        config
            .set("bootstrap.servers", brokers.join(","))
            .set("client.id", "bliss-producer")
            .set("message.timeout.ms", "10000")
            .set("socket.timeout.ms", "10000")
            .set("enable.idempotence", "true")
            .set("acks", "all")
            .set("compression.type", "none");
        security.apply_to(&mut config);
        let (producer, config_error) = match config.create() {
            Ok(producer) => (Some(producer), None),
            Err(error) => (
                None,
                Some(PublishError(format!(
                    "invalid kafka producer configuration: {error}"
                ))),
            ),
        };
        Self {
            producer,
            config_error,
            topic: topic.into(),
            retry_deadline: DEFAULT_RETRY_DEADLINE,
            brokers,
            security,
            client_id: "bliss-producer".to_owned(),
            partitioner: Partitioner::default(),
            partition_cache: Arc::new(RwLock::new(None)),
        }
    }

    /// Select the legacy key-to-partition mapping (default: kafka-go `Hash`; use `Partitioner::Murmur2` where the
    /// service being replaced is a Python/aiokafka producer).
    pub fn partitioner(mut self, partitioner: Partitioner) -> Self {
        self.partitioner = partitioner;
        self
    }

    pub fn retry_deadline(mut self, deadline: Duration) -> Self {
        self.retry_deadline = deadline;
        self
    }

    pub fn client_id(mut self, id: impl Into<String>) -> Self {
        self.client_id = id.into();
        let mut config = rdkafka::ClientConfig::new();
        config
            .set("bootstrap.servers", self.brokers.join(","))
            .set("client.id", &self.client_id)
            .set("message.timeout.ms", "10000")
            .set("socket.timeout.ms", "10000")
            .set("enable.idempotence", "true")
            .set("acks", "all")
            .set("compression.type", "none");
        self.security.apply_to(&mut config);
        match config.create() {
            Ok(producer) => {
                self.producer = Some(producer);
                self.config_error = None;
            }
            Err(error) => {
                self.producer = None;
                self.config_error = Some(PublishError(format!(
                    "invalid kafka producer configuration: {error}"
                )));
            }
        }
        self.partition_cache = Arc::new(RwLock::new(None));
        self
    }

    async fn partitions(&self) -> Result<usize, PublishError> {
        if let Some((count, fetched_at)) = *self.partition_cache.read().await
            && fetched_at.elapsed() < PARTITION_CACHE_TTL
        {
            return Ok(count);
        }
        let producer = self.producer.as_ref().ok_or_else(|| {
            self.config_error
                .clone()
                .unwrap_or_else(|| PublishError("kafka producer unavailable".to_owned()))
        })?;
        let producer = producer.clone();
        let topic = self.topic.clone();
        let deadline = self.retry_deadline;
        let metadata = tokio::task::spawn_blocking(move || {
            producer.client().fetch_metadata(Some(&topic), deadline)
        })
        .await
        .map_err(|error| PublishError(format!("metadata worker: {error}")))?
        .map_err(|e| PublishError(format!("fetch kafka metadata: {e}")))?;
        let topic = metadata
            .topics()
            .iter()
            .find(|topic| topic.name() == self.topic);
        let count = topic
            .and_then(|topic| match topic.error() {
                None => Some(topic.partitions().len()),
                Some(_) => None,
            })
            .filter(|count| *count > 0)
            .ok_or_else(|| {
                PublishError(format!(
                    "[3] Unknown Topic Or Partition: topic {} has no partitions in the metadata",
                    self.topic
                ))
            })?;
        *self.partition_cache.write().await = Some((count, Instant::now()));
        Ok(count)
    }

    pub async fn publish(&self, messages: &[Message]) -> Result<(), PublishError> {
        if messages.is_empty() {
            return Ok(());
        }
        let count = self.partitions().await?;
        self.publish_partitioned(messages, count, None).await
    }

    pub async fn publish_with_headers(
        &self,
        messages: &[Message],
        headers: &[Header],
    ) -> Result<(), PublishError> {
        if messages.is_empty() {
            return Ok(());
        }
        let count = self.partitions().await?;
        self.publish_partitioned(messages, count, Some(headers))
            .await
    }

    async fn publish_partitioned(
        &self,
        messages: &[Message],
        partition_count: usize,
        headers: Option<&[Header]>,
    ) -> Result<(), PublishError> {
        let producer = self.producer.as_ref().ok_or_else(|| {
            self.config_error
                .clone()
                .unwrap_or_else(|| PublishError("kafka producer unavailable".to_owned()))
        })?;
        let mut by_partition: Vec<Vec<Message>> =
            (0..partition_count).map(|_| Vec::new()).collect();
        for message in messages {
            let partition = self.partitioner.partition(&message.key, partition_count);
            by_partition[partition as usize].push(message.clone());
        }
        let topic = self.topic.clone();
        let deadline = self.retry_deadline;
        let owned_headers = headers.map(|items| {
            items
                .iter()
                .map(|header| (header.key.clone(), header.value.clone()))
                .collect::<Vec<_>>()
        });
        let mut tasks = Vec::new();
        for (partition, batch) in by_partition.into_iter().enumerate() {
            if batch.is_empty() {
                continue;
            }
            let producer = producer.clone();
            let topic = topic.clone();
            let headers = owned_headers.clone();
            tasks.push(tokio::spawn(async move {
                for message in batch {
                    let mut record = FutureRecord::to(&topic)
                        .payload(&message.value)
                        .key(&message.key)
                        .partition(partition as i32);
                    if let Some(headers) = &headers {
                        let mut owned = OwnedHeaders::new();
                        for (key, value) in headers {
                            owned = owned.insert(rdkafka::message::Header {
                                key,
                                value: Some(value.as_slice()),
                            });
                        }
                        record = record.headers(owned);
                    }
                    if let Err((error, _)) = producer.send(record, deadline).await {
                        return Err(PublishError(format!("write to {topic}: {error}")));
                    }
                }
                Ok::<(), PublishError>(())
            }));
        }
        for task in tasks {
            task.await
                .map_err(|error| PublishError(format!("producer worker: {error}")))??;
        }
        Ok(())
    }

    pub fn flush(&self) -> Result<(), PublishError> {
        let producer = self.producer.as_ref().ok_or_else(|| {
            self.config_error
                .clone()
                .unwrap_or_else(|| PublishError("kafka producer unavailable".to_owned()))
        })?;
        producer
            .flush(self.retry_deadline)
            .map_err(|errors| PublishError(format!("flush kafka producer: {errors:?}")))
    }
}
