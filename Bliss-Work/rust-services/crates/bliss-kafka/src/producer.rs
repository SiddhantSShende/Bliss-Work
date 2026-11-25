//! Kafka producer preserving the legacy kafka-go acknowledgement and partition contracts.
//!
//! Construction is lazy. Records are explicitly assigned the kafka-go Hash partition for
//! the topic's current partition count, preserving per-key ordering during rolling cutovers.

use std::time::Duration;

use rdkafka::producer::{FutureProducer, FutureRecord, Producer as RdkafkaProducer};

use crate::partitioner::Partitioner;
use crate::security::SecurityConfig;

pub const DEFAULT_RETRY_DEADLINE: Duration = Duration::from_secs(10);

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
        self
    }

    async fn partitions(&self) -> Result<usize, PublishError> {
        let producer = self.producer.as_ref().ok_or_else(|| {
            self.config_error
                .clone()
                .unwrap_or_else(|| PublishError("kafka producer unavailable".to_owned()))
        })?;
        let metadata = producer
            .client()
            .fetch_metadata(Some(&self.topic), self.retry_deadline)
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
        Ok(count)
    }

    pub async fn publish(&self, messages: &[Message]) -> Result<(), PublishError> {
        if messages.is_empty() {
            return Ok(());
        }
        let count = self.partitions().await?;
        let mut first_error = None;
        for message in messages {
            let partition = self.partitioner.partition(&message.key, count);
            let record = FutureRecord::to(&self.topic)
                .payload(&message.value)
                .key(&message.key)
                .partition(partition);
            let producer = self.producer.as_ref().ok_or_else(|| {
                self.config_error
                    .clone()
                    .unwrap_or_else(|| PublishError("kafka producer unavailable".to_owned()))
            })?;
            if let Err((error, _)) = producer.send(record, self.retry_deadline).await
                && first_error.is_none()
            {
                first_error = Some(PublishError(format!("write to {}: {error}", self.topic)));
            }
        }
        first_error.map_or(Ok(()), Err)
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
        let mut first_error = None;
        for message in messages {
            let partition = self.partitioner.partition(&message.key, count);
            let mut owned_headers = rdkafka::message::OwnedHeaders::new();
            for header in headers {
                owned_headers = owned_headers.insert(rdkafka::message::Header {
                    key: header.key.as_str(),
                    value: Some(header.value.as_slice()),
                });
            }
            let record = FutureRecord::to(&self.topic)
                .payload(&message.value)
                .key(&message.key)
                .partition(partition)
                .headers(owned_headers);
            let producer = self.producer.as_ref().ok_or_else(|| {
                self.config_error
                    .clone()
                    .unwrap_or_else(|| PublishError("kafka producer unavailable".to_owned()))
            })?;
            if let Err((error, _)) = producer.send(record, self.retry_deadline).await
                && first_error.is_none()
            {
                first_error = Some(PublishError(format!("write to {}: {error}", self.topic)));
            }
        }
        first_error.map_or(Ok(()), Err)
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
