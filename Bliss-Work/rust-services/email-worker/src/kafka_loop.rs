//! The consume-loop mechanics shared by both consumers, behind a trait so they run without a broker.
//!
//! Legacy semantics kept (`getmany` / `commit` / `seek`):
//!
//! * offsets are committed (manual, after the whole batch was handled) for every partition of the batch;
//! * on any transient failure NOTHING is committed and every partition is SEEKED BACK to the first message of
//!   this batch (not committing alone is not enough: the fetch position has moved, so the next fetch would
//!   succeed and its commit would carry the offset past the failed message); then a 2 s backoff;
//! * messages after a failed one in the same batch are still handled (legacy did not stop at the first
//!   failure); the ones that succeeded are 'sent' and skipped as duplicates on redelivery.
//!
//! `getmany(timeout_ms=1000, max_records=100)` returned as soon as data was buffered; `recv_batch` lingers up
//! to [`FETCH_LINGER`], so a lone message can wait up to 250 ms. Irrelevant for mail.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use bliss_kafka::consumer::{Consumer, ReceivedMessage};

use crate::ports::BoxFuture;

pub const MAX_RECORDS: usize = 100;
pub const FETCH_LINGER: Duration = Duration::from_millis(250);
/// Pause before a failed batch is re-read, so a dead SMTP relay or database is not hammered.
pub const RETRY_BACKOFF: Duration = Duration::from_secs(2);
/// Reconnect backoff caps (`_KAFKA_RECONNECT_MAX`).
pub const RECONNECT_MAX: Duration = Duration::from_secs(30);

/// Broker addresses + TLS/SASL settings for a consumer's client.
#[derive(Clone)]
pub struct KafkaParams {
    pub brokers: Vec<String>,
    pub security: bliss_kafka::security::SecurityConfig,
}

pub trait BatchSource: Send + Sync {
    fn fetch(&self) -> BoxFuture<'_, Result<Vec<ReceivedMessage>, String>>;
    fn commit(&self, topic: &str, partition: i32, offset: i64) -> Result<(), String>;
    fn seek(&self, topic: &str, partition: i32, offset: i64) -> Result<(), String>;
}

impl BatchSource for Consumer {
    fn fetch(&self) -> BoxFuture<'_, Result<Vec<ReceivedMessage>, String>> {
        Box::pin(async move {
            self.recv_batch(MAX_RECORDS, FETCH_LINGER)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn commit(&self, topic: &str, partition: i32, offset: i64) -> Result<(), String> {
        self.commit_offset(topic, partition, offset)
            .map_err(|e| e.to_string())
    }

    fn seek(&self, topic: &str, partition: i32, offset: i64) -> Result<(), String> {
        Consumer::seek(self, topic, partition, offset).map_err(|e| e.to_string())
    }
}

/// `(topic, partition)` -> messages in offset order, partitions in first-seen order.
pub type Partitions<'a> = Vec<((String, i32), Vec<&'a ReceivedMessage>)>;

pub fn by_partition(batch: &[ReceivedMessage]) -> Partitions<'_> {
    let mut grouped: Partitions<'_> = Vec::new();
    for m in batch {
        let key = (m.topic.clone(), m.partition);
        match grouped.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(m),
            None => grouped.push((key, vec![m])),
        }
    }
    for (_, v) in &mut grouped {
        v.sort_by_key(|m| m.offset);
    }
    grouped
}

/// Commit the whole batch (last offset of every partition). Returns the topics committed.
pub fn commit_batch(
    source: &dyn BatchSource,
    parts: &Partitions<'_>,
) -> Result<Vec<String>, String> {
    let mut topics: Vec<String> = Vec::new();
    for ((topic, partition), msgs) in parts {
        if let Some(last) = msgs.last() {
            source.commit(topic, *partition, last.offset)?;
            if !topics.contains(topic) {
                topics.push(topic.clone());
            }
        }
    }
    Ok(topics)
}

/// Rewind every partition to the first message of this batch so the retry is real.
pub fn seek_back(source: &dyn BatchSource, parts: &Partitions<'_>) {
    for ((topic, partition), msgs) in parts {
        if let Some(first) = msgs.first()
            && let Err(error) = source.seek(topic, *partition, first.offset)
        {
            tracing::warn!(topic = %topic, partition, error = %error, "seek_back_failed");
        }
    }
}

/// Reconnect delay: `min(base * 2^(attempt-1), 30 s)` for attempt >= 1.
pub fn reconnect_delay(base: Duration, attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(20);
    (base * (1u32 << shift)).min(RECONNECT_MAX)
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::sync::Mutex;

    pub fn msg(topic: &str, partition: i32, offset: i64) -> ReceivedMessage {
        ReceivedMessage {
            topic: topic.into(),
            partition,
            offset,
            key: None,
            payload: Some(Vec::new()),
            headers: Vec::new(),
            timestamp: Some(1),
        }
    }

    #[derive(Default)]
    pub struct Recorder {
        pub commits: Mutex<Vec<(String, i32, i64)>>,
        pub seeks: Mutex<Vec<(String, i32, i64)>>,
    }

    impl BatchSource for Recorder {
        fn fetch(&self) -> BoxFuture<'_, Result<Vec<ReceivedMessage>, String>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn commit(&self, t: &str, p: i32, o: i64) -> Result<(), String> {
            if let Ok(mut v) = self.commits.lock() {
                v.push((t.into(), p, o));
            }
            Ok(())
        }
        fn seek(&self, t: &str, p: i32, o: i64) -> Result<(), String> {
            if let Ok(mut v) = self.seeks.lock() {
                v.push((t.into(), p, o));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn grouping_orders_by_offset_and_keeps_first_seen_partition_order() {
        let batch = vec![
            msg("t", 1, 5),
            msg("t", 0, 9),
            msg("t", 1, 4),
            msg("u", 0, 1),
        ];
        let parts = by_partition(&batch);
        let keys: Vec<_> = parts.iter().map(|(k, _)| k.clone()).collect();
        assert_eq!(
            keys,
            [
                ("t".to_owned(), 1),
                ("t".to_owned(), 0),
                ("u".to_owned(), 0)
            ]
        );
        assert_eq!(
            parts[0].1.iter().map(|m| m.offset).collect::<Vec<_>>(),
            [4, 5]
        );
    }

    #[test]
    fn commit_takes_the_last_offset_and_seek_back_the_first_of_every_partition() {
        let batch = vec![msg("t", 0, 10), msg("t", 0, 11), msg("t", 1, 3)];
        let parts = by_partition(&batch);
        let rec = Recorder::default();
        let topics = commit_batch(&rec, &parts).unwrap_or_default();
        assert_eq!(topics, ["t"]);
        assert_eq!(
            *rec.commits.lock().map(|g| g.clone()).unwrap_or_default(),
            [("t".to_owned(), 0, 11), ("t".to_owned(), 1, 3)]
        );
        seek_back(&rec, &parts);
        assert_eq!(
            *rec.seeks.lock().map(|g| g.clone()).unwrap_or_default(),
            [("t".to_owned(), 0, 10), ("t".to_owned(), 1, 3)]
        );
    }

    #[test]
    fn reconnect_backoff_doubles_to_the_cap() {
        let b = Duration::from_secs(1);
        assert_eq!(reconnect_delay(b, 1), Duration::from_secs(1));
        assert_eq!(reconnect_delay(b, 2), Duration::from_secs(2));
        assert_eq!(reconnect_delay(b, 6), Duration::from_secs(30));
        assert_eq!(
            reconnect_delay(Duration::from_millis(500), 1),
            Duration::from_millis(500)
        );
    }
}
