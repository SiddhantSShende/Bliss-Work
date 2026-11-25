//! The dead-letter topic (`email-worker-dlq`): envelope construction and the Kafka sink.
//!
//! TWO envelopes, as in legacy, with deliberately different scrubbing:
//!
//! * Relay (`source: "relay"`): an ALLOW-list. Only opaque identifiers and the event's type/time survive; string
//!   values are cut to 128 characters; the outbound `envelope` address becomes `envelopeHash` (16 hex of the
//!   SHA-256 of the stripped, lower-cased address); `reason` is address-redacted and cut to 300 characters.
//! * Worker (`source: "invite"`): a DENY-list for secrets PLUS personal-data scrubbing. [`SECRET_URL_FIELDS`] are
//!   removed (as in legacy); INTENTIONAL SECURITY DEVIATION FROM LEGACY (2026-11-25, owner-approved): every field whose
//!   name ends in `email` (case-insensitive: `email`, `ownerEmail`, `recipientEmail`) is dropped, every remaining string
//!   value (at any depth) and `reason` have e-mail addresses replaced by `<email>`, and the envelope carries
//!   `"schema": 2`. Legacy copied the invitee/user `email` and the raw SMTP reply (which usually quotes the recipient)
//!   to Kafka, which has no ACLs. Correlation and replay need only `eventId`/`type` (+ org/user ids): the single-use
//!   secrets and the recipient are re-read from the outbox row / auth-svc by `eventId`, never from the DLQ. Records
//!   written before this change (no `schema` key) keep their old shape and are read the same way; they are NOT rewritten.
//!
//! Legacy `json.dumps` writes `", "` / `": "` separators and ASCII-escapes non-ASCII; `serde_json` writes
//! compact UTF-8. Both are the same JSON. The message key is the event id (legacy sent no key); the Kafka
//! trace-context header is not injected (OpenTelemetry is not ported).
//!
//! STATUS: compiled and unit-tested (see `tests` below and `testkit.rs`); not exercised against a broker.

use bliss_kafka::producer::{Message, Producer};
use bliss_kafka::security::SecurityConfig;
use serde_json::{Map, Value, json};

use crate::logsafe::{redact_email_addresses, sha256_hex16};
use crate::ports::{BoxFuture, DlqSink};
use crate::pyval::{Event, take_chars};

/// Raw single-use secrets that must never reach Kafka in any form.
pub const SECRET_URL_FIELDS: [&str; 5] = [
    "resetUrl",
    "verifyUrl",
    "inviteUrl",
    "ownerEmail",
    "recipientEmail",
];

pub const DLQ_EVENT_FIELDS: [&str; 13] = [
    "eventId",
    "type",
    "orgId",
    "occurredAt",
    "mailId",
    "messageId",
    "conversationId",
    "taskId",
    "recipientId",
    "assigneeId",
    "senderId",
    "authorId",
    "providerCopy",
];
pub const DLQ_VALUE_MAX: usize = 128;
pub const DLQ_REASON_MAX: usize = 300;

/// The allow-listed, content-free view of `event` that may reach the DLQ from the relay.
pub fn relay_dlq_event(event: &Event) -> Value {
    let mut safe = Map::new();
    for key in DLQ_EVENT_FIELDS {
        match event.get(key) {
            Some(Value::String(s)) => {
                safe.insert(key.to_owned(), Value::String(take_chars(s, DLQ_VALUE_MAX)));
            }
            // Scalars only: a nested object under an allow-listed name is not an id.
            Some(v @ (Value::Bool(_) | Value::Number(_))) => {
                safe.insert(key.to_owned(), v.clone());
            }
            _ => {}
        }
    }
    if let Some(Value::String(envelope)) = event.get("envelope")
        && !envelope.is_empty()
    {
        safe.insert(
            "envelopeHash".to_owned(),
            Value::String(sha256_hex16(&envelope.trim().to_lowercase())),
        );
    }
    Value::Object(safe)
}

pub fn relay_dlq_envelope(event: &Event, error: &str) -> Vec<u8> {
    let reason = take_chars(&redact_email_addresses(error), DLQ_REASON_MAX);
    json!({"reason": reason, "source": "relay", "event": relay_dlq_event(event)})
        .to_string()
        .into_bytes()
}

/// A DLQ field that holds an e-mail address by name (`email`, `ownerEmail`, `recipientEmail`, ...).
fn is_email_field(key: &str) -> bool {
    key.to_ascii_lowercase().ends_with("email")
}

/// Recursively redact addresses inside string values. Numbers, booleans and structure are untouched.
fn scrub_value(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(redact_email_addresses(s)),
        Value::Array(items) => Value::Array(items.iter().map(scrub_value).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| !is_email_field(k))
                .map(|(k, v)| (k.clone(), scrub_value(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn worker_dlq_envelope(event: &Event, error: &str) -> Vec<u8> {
    let safe: Map<String, Value> = event
        .iter()
        .filter(|(k, _)| !SECRET_URL_FIELDS.contains(&k.as_str()) && !is_email_field(k))
        .map(|(k, v)| (k.clone(), scrub_value(v)))
        .collect();
    json!({
        "reason": redact_email_addresses(error),
        "source": "invite",
        "schema": 2,
        "event": Value::Object(safe),
    })
    .to_string()
    .into_bytes()
}

pub struct KafkaDlq {
    producer: Producer,
}

impl KafkaDlq {
    /// Lazy: construction never connects.
    pub fn new(brokers: Vec<String>, topic: &str, security: SecurityConfig) -> Self {
        // Legacy producer is Python/aiokafka (murmur2); see bliss-kafka partitioner.
        Self {
            producer: Producer::new(brokers, topic, security)
                .partitioner(bliss_kafka::partitioner::Partitioner::Murmur2),
        }
    }
}

impl DlqSink for KafkaDlq {
    fn publish(&self, key: String, value: Vec<u8>) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            self.producer
                .publish(&[Message {
                    key: key.into_bytes(),
                    value,
                }])
                .await
                .map_err(|e| e.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(v: Value) -> Event {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn relay_allow_list_drops_content_and_hashes_the_envelope() {
        let e = ev(json!({
            "eventId": "e1", "type": "mail.outbound", "orgId": "o", "mailId": "m",
            "envelope": " Jane@X.com ", "to": ["a@b.c"], "subject": "secret", "bodyText": "secret",
            "attachments": [{"id": "1"}], "authorId": {"nested": "x"}, "providerCopy": true,
            "body": "hello", "title": "t"
        }));
        let out = relay_dlq_event(&e);
        let obj = out.as_object().cloned().unwrap_or_default();
        assert_eq!(obj.get("eventId"), Some(&json!("e1")));
        assert_eq!(obj.get("providerCopy"), Some(&json!(true)));
        for dropped in [
            "to",
            "subject",
            "bodyText",
            "attachments",
            "authorId",
            "envelope",
            "body",
            "title",
        ] {
            assert!(!obj.contains_key(dropped), "{dropped}");
        }
        let hash = obj
            .get("envelopeHash")
            .and_then(Value::as_str)
            .unwrap_or("");
        assert_eq!(hash.len(), 16);
        assert_eq!(hash, sha256_hex16("jane@x.com"));
        assert!(!out.to_string().contains("jane@x.com") && !out.to_string().contains("Jane"));
    }

    #[test]
    fn relay_values_and_reason_are_bounded_and_redacted() {
        let e = ev(json!({"eventId": "x".repeat(500)}));
        let out = relay_dlq_event(&e);
        assert_eq!(out["eventId"].as_str().map(str::len), Some(128));
        let env: Value = serde_json::from_slice(&relay_dlq_envelope(
            &e,
            &format!("550 <jane@x.com> {}", "y".repeat(500)),
        ))
        .unwrap_or(Value::Null);
        let reason = env["reason"].as_str().unwrap_or("");
        assert!(
            reason.len() <= 300 && !reason.contains("jane@x.com") && reason.contains("<<email>>")
        );
        assert_eq!(env["source"], "relay");
    }

    #[test]
    fn worker_envelope_drops_secrets_and_every_email_field() {
        let e = ev(json!({
            "eventId": "e", "type": "password.reset.requested", "userId": "u", "email": "a@b.test",
            "resetUrl": "https://app/reset?token=SUPER-SECRET", "ownerEmail": "o@x.com", "recipientEmail": "r@x.com",
            "inviteUrl": "i", "verifyUrl": "v", "orgId": "o1", "inviteeEMAIL": "caps@x.com"
        }));
        let raw = worker_dlq_envelope(&e, "smtp connection refused");
        let text = String::from_utf8_lossy(&raw).into_owned();
        for leaked in [
            "SUPER-SECRET",
            "o@x.com",
            "r@x.com",
            "a@b.test",
            "caps@x.com",
        ] {
            assert!(
                !text.contains(leaked),
                "{leaked} must not reach the DLQ: {text}"
            );
        }
        let env: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        assert_eq!(env["source"], "invite");
        assert_eq!(
            env["schema"], 2,
            "new records are marked so tooling can tell them from legacy ones"
        );
        // Correlation and replay identifiers survive.
        assert_eq!(env["event"]["eventId"], "e");
        assert_eq!(env["event"]["type"], "password.reset.requested");
        assert_eq!(env["event"]["userId"], "u");
        assert_eq!(env["event"]["orgId"], "o1");
        assert_eq!(
            env["reason"], "smtp connection refused",
            "a reason without an address is unchanged"
        );
    }

    #[test]
    fn worker_envelope_redacts_addresses_in_reason_and_in_nested_values() {
        let e = ev(json!({
            "eventId": "e", "orgName": "Acme", "note": "contact jane@acme.test please",
            "nested": {"deep": ["x", "mail bob@acme.test now"], "inviterEmail": "z@acme.test", "n": 7, "ok": true}
        }));
        let raw = worker_dlq_envelope(&e, "550 5.1.1 <jane@acme.test>: user unknown");
        let text = String::from_utf8_lossy(&raw).into_owned();
        for leaked in ["jane@acme.test", "bob@acme.test", "z@acme.test"] {
            assert!(!text.contains(leaked), "{leaked}: {text}");
        }
        let env: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        assert_eq!(
            env["event"]["orgName"], "Acme",
            "ordinary text is untouched"
        );
        assert_eq!(env["event"]["nested"]["n"], 7);
        assert_eq!(env["event"]["nested"]["ok"], true);
        assert!(
            env["reason"]
                .as_str()
                .is_some_and(|r| r.contains("user unknown") && r.starts_with("550 5.1.1"))
        );
    }

    /// Records already on the topic were written by the legacy worker (no `schema`, address present). The envelope keys are
    /// unchanged, so anything that reads `reason` / `source` / `event.eventId` keeps working on both generations.
    #[test]
    fn legacy_records_and_new_records_share_the_envelope_shape() {
        let legacy = r#"{"reason": "smtp down", "source": "invite", "event": {"eventId": "e", "type": "invite.created", "email": "a@b.test"}}"#;
        let old: Value = serde_json::from_str(legacy).unwrap_or(Value::Null);
        let new: Value = serde_json::from_slice(&worker_dlq_envelope(
            &ev(json!({"eventId": "e", "type": "invite.created", "email": "a@b.test"})),
            "smtp down",
        ))
        .unwrap_or(Value::Null);
        for key in ["reason", "source", "event"] {
            assert!(old.get(key).is_some() && new.get(key).is_some(), "{key}");
        }
        assert_eq!(old["event"]["eventId"], new["event"]["eventId"]);
        assert_eq!(old["event"]["type"], new["event"]["type"]);
        assert!(old.get("schema").is_none() && new["schema"] == 2);
    }
}
