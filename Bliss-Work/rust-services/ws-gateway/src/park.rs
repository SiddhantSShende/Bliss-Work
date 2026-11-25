//! Parking of owed replay-outbox writes, the port of `internal/durable/park.go`.
//!
//! When an outbox write for some recipient can never succeed (Redis refuses the key) or keeps failing while
//! Redis serves other writes, the delivery router must not stop the whole partition behind it for ever. It
//! PARKS the owed write on a Kafka topic instead: the produce is acks=all and its error is surfaced, so a
//! failure to park leaves the offset uncommitted and the write owed. Nothing is ever silently dropped. The
//! `outbox-redrive` tool later replays parked records into Redis.
//!
//! The wire format ([`Record`], version 1) is shared with the Go gateway and `outbox-redrive`: a record
//! parked by one implementation must be redrivable by the other.
//!
//! Known difference: Go counts a generic `ERR ` reply as "rejected" as well as `WRONGTYPE`; the shared Redis
//! client here exposes only the error text, so only `WRONGTYPE` is recognised (see
//! `bliss_redis::RedisError::is_rejected`). That parks LESS aggressively, never more.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::time::Duration;

use base64::Engine as _;
use bliss_kafka::producer::{Message, Producer};
use bliss_kafka::security::SecurityConfig;
use serde::{Deserialize, Serialize};

/// Schema version of [`Record`]. A reader refuses a version it does not know.
pub const PARKED_VERSION: i32 = 1;

/// Parking reasons. Bounded: they label a metric.
pub const REASON_REJECTED: &str = "rejected";
pub const REASON_TIMEOUT: &str = "timeout";

/// Keeps one parked message far below the broker's default 1 MiB limit even with a full-size payload.
pub const MAX_RECIPIENTS_PER_RECORD: usize = 2000;
pub const MAX_PARKED_BYTES: usize = 900 << 10;

#[derive(Debug, thiserror::Error)]
pub enum ParkError {
    #[error("durable: parked record exceeds the message size limit")]
    TooLarge,
    #[error("{0}")]
    Encode(String),
    #[error("{0}")]
    Publish(String),
    #[error("durable: unsupported parked record version {0}")]
    UnsupportedVersion(i32),
    #[error("durable: parked record has no recipients or payload")]
    Empty,
}

/// The unit written to the parked topic. `recipients` are only the users still owed.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    #[serde(default)]
    pub v: i32,
    #[serde(default)]
    pub parked_at: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub attempts: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub err: String,
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
    pub partition: i32,
    #[serde(default)]
    pub offset: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub event_id: String,
    #[serde(default, rename = "type", skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default)]
    pub score_ms: i64,
    /// Standard base64 of exactly the bytes the outbox would have held (Go's `[]byte` encoding).
    #[serde(default)]
    pub outbox: String,
    #[serde(default)]
    pub recipients: Vec<String>,
}

impl Record {
    pub fn outbox_bytes(&self) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(self.outbox.as_bytes())
            .unwrap_or_default()
    }

    pub fn set_outbox(&mut self, bytes: &[u8]) {
        self.outbox = base64::engine::general_purpose::STANDARD.encode(bytes);
    }
}

/// Turn a record into one or more Kafka messages, splitting a long recipient list so each stays well inside
/// the message limit. The key is the event id so a given event's records share a partition.
pub fn encode(record: &Record) -> Result<Vec<Message>, ParkError> {
    let key = if record.event_id.is_empty() {
        format!("{}/{}/{}", record.topic, record.partition, record.offset).into_bytes()
    } else {
        record.event_id.clone().into_bytes()
    };
    let mut out = Vec::new();
    for part in record.recipients.chunks(MAX_RECIPIENTS_PER_RECORD) {
        let mut piece = record.clone();
        piece.v = PARKED_VERSION;
        piece.recipients = part.to_vec();
        let value =
            serde_json::to_vec(&piece).map_err(|error| ParkError::Encode(error.to_string()))?;
        if value.len() > MAX_PARKED_BYTES {
            return Err(ParkError::TooLarge);
        }
        out.push(Message {
            key: key.clone(),
            value,
        });
    }
    Ok(out)
}

/// Parse one parked message.
pub fn decode(value: &[u8]) -> Result<Record, ParkError> {
    let record: Record =
        serde_json::from_slice(value).map_err(|error| ParkError::Encode(error.to_string()))?;
    if record.v != PARKED_VERSION {
        return Err(ParkError::UnsupportedVersion(record.v));
    }
    if record.recipients.is_empty() || record.outbox.is_empty() {
        return Err(ParkError::Empty);
    }
    // Go's `[]byte` field refuses invalid base64 at decode time; an `outbox_bytes()` of `unwrap_or_default`
    // would otherwise turn it into an EMPTY member written to every recipient's outbox.
    match base64::engine::general_purpose::STANDARD.decode(record.outbox.as_bytes()) {
        Ok(bytes) if !bytes.is_empty() => {}
        Ok(_) => return Err(ParkError::Empty),
        Err(error) => {
            return Err(ParkError::Encode(format!(
                "parked record outbox is not base64: {error}"
            )));
        }
    }
    Ok(record)
}

/// When an owed write is given up on, not by dropping it but by parking it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParkPolicy {
    /// How many consecutive times Redis must have refused a recipient's write before it is parked.
    pub rejected_attempts: u32,
    /// How long an owed write may keep failing before it is parked when the failure is not a rejection.
    /// Applies only while the store is demonstrably serving other writes RIGHT NOW: during a general
    /// outage nothing is parked, because the source records are still in Kafka and the right behaviour is to
    /// wait. Zero disables the age rule.
    pub after: Duration,
}

/// Used when none is configured (`DefaultParkPolicy` in Go).
pub const DEFAULT_PARK_POLICY: ParkPolicy = ParkPolicy {
    rejected_attempts: 3,
    after: Duration::from_secs(15 * 60),
};

impl ParkPolicy {
    fn age_rule(&self, age: Duration, healthy: bool) -> bool {
        !self.after.is_zero() && healthy && age >= self.after
    }

    /// The owed users to park now. `refusals` is each owed recipient's current run of consecutive
    /// refusals; `healthy` must mean "a write landed in the attempt just made, or very recently".
    pub fn select(
        &self,
        age: Duration,
        healthy: bool,
        owed: &[String],
        refusals: &HashMap<String, u32>,
    ) -> Vec<String> {
        if self.age_rule(age, healthy) {
            return owed.to_vec();
        }
        if self.rejected_attempts == 0 {
            return Vec::new();
        }
        owed.iter()
            .filter(|user| refusals.get(*user).copied().unwrap_or(0) >= self.rejected_attempts)
            .cloned()
            .collect()
    }

    /// Why [`ParkPolicy::select`] chose to park, for the metric and the record.
    pub fn reason(&self, age: Duration, healthy: bool) -> &'static str {
        if self.age_rule(age, healthy) {
            REASON_TIMEOUT
        } else {
            REASON_REJECTED
        }
    }
}

/// Carry per-recipient refusal runs forward one attempt: a recipient refused again has its run extended,
/// one that was not refused (it landed, or merely failed to be served) starts over.
pub fn next_refusals(previous: &HashMap<String, u32>, rejected: &[String]) -> HashMap<String, u32> {
    rejected
        .iter()
        .map(|user| (user.clone(), previous.get(user).copied().unwrap_or(0) + 1))
        .collect()
}

/// Parks records on a Kafka topic (acks=all through the shared producer; the topic must exist).
pub struct KafkaParker {
    producer: Producer,
}

impl KafkaParker {
    pub fn new(brokers: Vec<String>, topic: impl Into<String>, security: SecurityConfig) -> Self {
        Self {
            producer: Producer::new(brokers, topic, security).client_id("delivery-svc-park"),
        }
    }

    /// `Ok` only once every message is durably stored.
    pub async fn park(&self, record: &Record) -> Result<(), ParkError> {
        let messages = encode(record)?;
        self.producer
            .publish(&messages)
            .await
            .map_err(|error| ParkError::Publish(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(recipients: usize) -> Record {
        let mut record = Record {
            reason: REASON_REJECTED.into(),
            topic: "messaging.events.v1".into(),
            partition: 3,
            offset: 77,
            event_id: "e1".into(),
            kind: "channel.message.created".into(),
            score_ms: 123,
            recipients: (0..recipients).map(|i| format!("u{i}")).collect(),
            ..Record::default()
        };
        record.set_outbox(b"\x01raw-bytes");
        record
    }

    #[test]
    fn a_record_round_trips_and_is_versioned() {
        let messages = encode(&record(2)).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].key, b"e1");
        let decoded = decode(&messages[0].value).unwrap();
        assert_eq!(decoded.v, PARKED_VERSION);
        assert_eq!(decoded.recipients, ["u0", "u1"]);
        assert_eq!(decoded.outbox_bytes(), b"\x01raw-bytes");
        assert_eq!(decoded.score_ms, 123);
        let text = String::from_utf8(messages[0].value.clone()).unwrap();
        assert!(
            text.contains(r#""eventId":"e1""#)
                && text.contains(r#""type":"channel.message.created""#)
        );
        assert!(
            !text.contains(r#""err""#),
            "an empty err is omitted like Go's omitempty"
        );
    }

    #[test]
    fn a_long_recipient_list_is_split_and_every_piece_keeps_the_key() {
        let messages = encode(&record(MAX_RECIPIENTS_PER_RECORD * 2 + 1)).unwrap();
        assert_eq!(messages.len(), 3);
        assert!(messages.iter().all(|m| m.key == b"e1"));
        let total: usize = messages
            .iter()
            .map(|m| decode(&m.value).unwrap().recipients.len())
            .sum();
        assert_eq!(total, MAX_RECIPIENTS_PER_RECORD * 2 + 1);
    }

    #[test]
    fn the_key_falls_back_to_the_source_position_without_an_event_id() {
        let mut r = record(1);
        r.event_id.clear();
        assert_eq!(encode(&r).unwrap()[0].key, b"messaging.events.v1/3/77");
    }

    #[test]
    fn an_oversized_payload_cannot_be_parked() {
        let mut r = record(1);
        r.set_outbox(&vec![7u8; MAX_PARKED_BYTES]);
        assert!(matches!(encode(&r), Err(ParkError::TooLarge)));
    }

    #[test]
    fn decode_refuses_unknown_versions_and_empty_records() {
        assert!(matches!(
            decode(br#"{"v":2,"outbox":"AQ==","recipients":["u"]}"#),
            Err(ParkError::UnsupportedVersion(2))
        ));
        assert!(matches!(
            decode(br#"{"v":1,"outbox":"AQ==","recipients":[]}"#),
            Err(ParkError::Empty)
        ));
        assert!(matches!(
            decode(br#"{"v":1,"outbox":"","recipients":["u"]}"#),
            Err(ParkError::Empty)
        ));
        assert!(decode(b"nope").is_err());
        assert!(
            decode(br#"{"v":1,"outbox":"!!!","recipients":["u"]}"#).is_err(),
            "invalid base64 is undecodable"
        );
    }

    #[test]
    fn rejected_recipients_are_parked_only_after_enough_consecutive_refusals() {
        let policy = DEFAULT_PARK_POLICY;
        let owed = vec!["a".to_owned(), "b".to_owned()];
        let mut refusals = HashMap::new();
        refusals.insert("a".to_owned(), 3);
        refusals.insert("b".to_owned(), 2);
        assert_eq!(
            policy.select(Duration::from_secs(1), false, &owed, &refusals),
            ["a"]
        );
        assert_eq!(
            policy.reason(Duration::from_secs(1), false),
            REASON_REJECTED
        );
    }

    #[test]
    fn the_age_rule_needs_a_healthy_store_and_parks_everyone_owed() {
        let policy = DEFAULT_PARK_POLICY;
        let owed = vec!["a".to_owned(), "b".to_owned()];
        let none = HashMap::new();
        let old = Duration::from_secs(16 * 60);
        assert_eq!(policy.select(old, true, &owed, &none), owed);
        assert_eq!(policy.reason(old, true), REASON_TIMEOUT);
        // a general outage (store not healthy) never parks on age: the records are still in Kafka
        assert!(policy.select(old, false, &owed, &none).is_empty());
        // too young
        assert!(
            policy
                .select(Duration::from_secs(60), true, &owed, &none)
                .is_empty()
        );
        // age rule disabled
        let off = ParkPolicy {
            after: Duration::ZERO,
            ..policy
        };
        assert!(off.select(old, true, &owed, &none).is_empty());
        let never = ParkPolicy {
            rejected_attempts: 0,
            ..policy
        };
        assert!(never.select(Duration::ZERO, true, &owed, &none).is_empty());
    }

    #[test]
    fn refusal_runs_extend_for_repeat_offenders_and_reset_otherwise() {
        let mut previous = HashMap::new();
        previous.insert("a".to_owned(), 2);
        previous.insert("gone".to_owned(), 5);
        let next = next_refusals(&previous, &["a".to_owned(), "b".to_owned()]);
        assert_eq!(next.get("a"), Some(&3));
        assert_eq!(next.get("b"), Some(&1));
        assert!(
            !next.contains_key("gone"),
            "a recipient not refused this time starts over"
        );
        assert!(next_refusals(&previous, &[]).is_empty());
    }
}
