use std::time::Duration;

use rdkafka::Offset;
use rdkafka::consumer::{CommitMode, Consumer as RdkafkaConsumer, StreamConsumer};
use rdkafka::message::{Headers, Message as RdkafkaMessage};
use rdkafka::topic_partition_list::TopicPartitionList;

use crate::security::SecurityConfig;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub key: String,
    pub value: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
pub struct ReceivedMessage {
    pub topic: String,
    pub partition: i32,
    pub offset: i64,
    pub key: Option<Vec<u8>>,
    pub payload: Option<Vec<u8>>,
    pub headers: Vec<Header>,
    pub timestamp: Option<i64>,
}

#[derive(Clone, Debug, thiserror::Error)]
#[error("{0}")]
pub struct ConsumerError(String);

impl ReceivedMessage {
    pub fn w3c_traceparent(&self) -> Option<&[u8]> {
        self.headers
            .iter()
            .find(|header| header.key.eq_ignore_ascii_case("traceparent"))
            .and_then(|header| header.value.as_deref())
    }
}

pub struct Consumer {
    inner: StreamConsumer,
}

impl Consumer {
    pub fn new(
        brokers: &[String],
        group_id: &str,
        topics: &[&str],
        security: SecurityConfig,
    ) -> Result<Self, ConsumerError> {
        Self::with_offset_reset(brokers, group_id, topics, security, "earliest")
    }

    /// Like [`Consumer::new`] with an explicit `auto.offset.reset` for a group with no committed offset
    /// (`"earliest"` or `"latest"`). A consumer that must NOT backfill (telemetry-svc: a new group pointed
    /// at `earliest` would replay every event the topics ever held) passes `"latest"`.
    pub fn with_offset_reset(
        brokers: &[String],
        group_id: &str,
        topics: &[&str],
        security: SecurityConfig,
        offset_reset: &str,
    ) -> Result<Self, ConsumerError> {
        let mut config = rdkafka::ClientConfig::new();
        config
            .set("bootstrap.servers", brokers.join(","))
            .set("group.id", group_id)
            .set("enable.auto.commit", "false")
            .set("enable.auto.offset.store", "false")
            .set("auto.offset.reset", offset_reset)
            .set("socket.timeout.ms", "10000")
            .set("session.timeout.ms", "10000");
        security.apply_to(&mut config);
        let inner: StreamConsumer = config.create().map_err(|error| {
            ConsumerError(format!("invalid kafka consumer configuration: {error}"))
        })?;
        inner
            .subscribe(topics)
            .map_err(|error| ConsumerError(format!("subscribe to kafka topics: {error}")))?;
        Ok(Self { inner })
    }

    pub async fn recv(&self) -> Result<ReceivedMessage, ConsumerError> {
        match self.inner.recv().await {
            Ok(message) => {
                let headers = message
                    .headers()
                    .map(|headers| {
                        (0..headers.count())
                            .map(|index| {
                                let header = headers.get(index);
                                Header {
                                    key: header.key.to_owned(),
                                    value: header.value.map(ToOwned::to_owned),
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(ReceivedMessage {
                    topic: message.topic().to_owned(),
                    partition: message.partition(),
                    offset: message.offset(),
                    key: message.key().map(ToOwned::to_owned),
                    payload: message.payload().map(ToOwned::to_owned),
                    headers,
                    timestamp: message.timestamp().to_millis(),
                })
            }
            Err(error) => Err(ConsumerError(format!(
                "kafka consumer receive failed: {error}"
            ))),
        }
    }

    pub async fn recv_batch(
        &self,
        max_records: usize,
        linger: Duration,
    ) -> Result<Vec<ReceivedMessage>, ConsumerError> {
        if max_records == 0 {
            return Ok(Vec::new());
        }
        let deadline = tokio::time::Instant::now() + linger;
        let mut batch = Vec::with_capacity(max_records);
        while batch.len() < max_records {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() && !batch.is_empty() {
                break;
            }
            match tokio::time::timeout(remaining, self.recv()).await {
                Ok(Ok(message)) => batch.push(message),
                Ok(Err(error)) => return Err(error),
                Err(_) => break,
            }
        }
        Ok(batch)
    }

    pub fn commit_offset(
        &self,
        topic: &str,
        partition: i32,
        offset: i64,
    ) -> Result<(), ConsumerError> {
        let mut tpl = TopicPartitionList::new();
        tpl.add_partition_offset(topic, partition, Offset::Offset(offset + 1))
            .map_err(|error| ConsumerError(format!("build kafka offset: {error}")))?;
        self.inner
            .commit(&tpl, CommitMode::Async)
            .map_err(|error| ConsumerError(format!("commit kafka offset: {error}")))
    }

    pub fn seek(&self, topic: &str, partition: i32, offset: i64) -> Result<(), ConsumerError> {
        self.inner
            .seek(
                topic,
                partition,
                Offset::Offset(offset),
                Duration::from_secs(10),
            )
            .map_err(|error| ConsumerError(format!("seek kafka offset: {error}")))
    }

    pub fn pause(&self, topic: &str, partitions: &[i32]) -> Result<(), ConsumerError> {
        let mut tpl = TopicPartitionList::new();
        for partition in partitions {
            tpl.add_partition(topic, *partition);
        }
        self.inner
            .pause(&tpl)
            .map_err(|error| ConsumerError(format!("pause kafka partitions: {error}")))
    }

    pub fn resume(&self, topic: &str, partitions: &[i32]) -> Result<(), ConsumerError> {
        let mut tpl = TopicPartitionList::new();
        for partition in partitions {
            tpl.add_partition(topic, *partition);
        }
        self.inner
            .resume(&tpl)
            .map_err(|error| ConsumerError(format!("resume kafka partitions: {error}")))
    }
}
