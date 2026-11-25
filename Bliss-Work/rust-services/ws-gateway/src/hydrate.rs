//! Replay hydration, the port of `services/ws-gateway/internal/hydrate/hydrate.go`.
//!
//! The replay outbox may hold, instead of a full event, the 33-byte compact reference
//! `contract::try_compact` writes for `message.created` (marker byte + eventId + messageId as raw UUIDs). Before a
//! reconnecting client sees anything, every reference is swapped for the full event, reconstructed server-side
//! from messaging-svc's `POST /internal/messages/hydrate`, so the client wire contract is unchanged.
//!
//! * entries come back in the SAME order; non-reference entries pass through untouched;
//! * an id messaging-svc answered for but did not return (the message no longer exists) is DROPPED: a permanent
//!   fact about the message, the same posture as an entry the outbox trim/TTL already drops;
//! * a FAILURE OF THE CALL ITSELF (timeout, 5xx, network, after 3 jittered attempts) is returned as an error:
//!   the caller must NOT send `replay.done`. Dropping the entries and carrying on looked like an empty catch-up,
//!   and the client's cursor, which advances to the newest event it sees, never asked for them again; this
//!   happens exactly during a reconnect storm, when the endpoint is most likely to struggle. The entries are
//!   still in the outbox for the next attempt;
//! * `eventId` is re-embedded from the Redis reference, NEVER taken from messaging-svc (the client's eventId
//!   dedup needs it verbatim).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::ack::retry_delay;
use crate::contract::{decode_compact_ref, nullable};
use crate::ws_metrics::{self, STAGE_HYDRATE};

pub const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
/// messaging-svc's own cap on this endpoint (`maxHydrateBatch`).
pub const MAX_BATCH: usize = 256;
/// One call is tried this many times (1 initial + 2 retries): the caller is a websocket handshake and a client is
/// waiting on `replay.done`.
pub const FETCH_MAX_ATTEMPTS: u32 = 3;

fn is_false(value: &bool) -> bool {
    !*value
}

/// messaging-svc's `hydrateMessageResp` field-for-field, plus the type/eventId re-embedded here. Field ORDER and
/// the omit-when-empty rules are the Go struct's (`omitempty`), because this is what a client parses.
///
/// `orgId` and `clientMsgId` are REQUIRED by the client's ServerEvent schema: a frame missing either fails
/// validation and is dropped, so the replay entry would vanish.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireMessageCreated {
    #[serde(rename = "type", default, deserialize_with = "nullable")]
    pub event_type: String,
    #[serde(rename = "eventId", default, deserialize_with = "nullable")]
    pub event_id: String,
    #[serde(rename = "orgId", default, deserialize_with = "nullable")]
    pub org_id: String,
    #[serde(rename = "clientMsgId", default, deserialize_with = "nullable")]
    pub client_msg_id: String,
    #[serde(rename = "conversationId", default, deserialize_with = "nullable")]
    pub conversation_id: String,
    #[serde(rename = "messageId", default, deserialize_with = "nullable")]
    pub message_id: String,
    #[serde(
        rename = "threadId",
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub thread_id: String,
    #[serde(
        rename = "parentMessageId",
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub parent_message_id: String,
    #[serde(rename = "isThreadRoot", default, deserialize_with = "nullable")]
    pub is_thread_root: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub seq: i64,
    #[serde(rename = "senderId", default, deserialize_with = "nullable")]
    pub sender_id: String,
    #[serde(rename = "recipientId", default, deserialize_with = "nullable")]
    pub recipient_id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub body: String,
    #[serde(rename = "occurredAt", default, deserialize_with = "nullable")]
    pub occurred_at: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub kind: String,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub origin: String,
    #[serde(
        rename = "replyToId",
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub reply_to_id: String,
    #[serde(
        rename = "isForward",
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "is_false"
    )]
    pub is_forward: bool,
    #[serde(
        rename = "forwardPlatform",
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "String::is_empty"
    )]
    pub forward_platform: String,
}

/// The message ids of every compact reference in `entries`, in order (duplicates kept: harmless to the server,
/// and the order is what the chunking is asserted against).
pub fn reference_ids(entries: &[Vec<u8>]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|entry| decode_compact_ref(entry).map(|(_, message_id)| message_id))
        .collect()
}

/// Swap every compact reference for its reconstruction, same order; references with no resolution are dropped;
/// anything else passes through untouched.
pub fn assemble(
    entries: Vec<Vec<u8>>,
    resolved: &HashMap<String, WireMessageCreated>,
) -> Vec<Vec<u8>> {
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some((event_id, message_id)) = decode_compact_ref(&entry) else {
            out.push(entry);
            continue;
        };
        // messaging-svc answered but has no such message (deleted/purged): nothing to replay, REST backfill
        // remains available.
        let Some(found) = resolved.get(&message_id) else {
            continue;
        };
        let mut message = found.clone();
        message.event_type = "message.created".to_owned();
        message.event_id = event_id;
        if let Ok(raw) = serde_json::to_vec(&message) {
            out.push(raw);
        }
    }
    out
}

#[derive(Debug, thiserror::Error)]
pub enum HydrateError {
    #[error("hydrate failed after 3 attempts: {0}")]
    Failed(String),
    #[error("hydrate cancelled")]
    Cancelled,
}

pub struct Hydrator {
    base_url: String,
    token: String,
    client: reqwest::Client,
}

impl Hydrator {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            token: token.into(),
            client,
        })
    }

    /// Entries with every compact reference replaced by its full JSON. An `Err` means the replay must not be
    /// completed (see the module docs).
    pub async fn hydrate(&self, entries: Vec<Vec<u8>>) -> Result<Vec<Vec<u8>>, HydrateError> {
        let ids = reference_ids(&entries);
        if ids.is_empty() {
            return Ok(entries);
        }
        let mut resolved: HashMap<String, WireMessageCreated> = HashMap::with_capacity(ids.len());
        // Chunked to messaging-svc's cap: a larger burst can never silently lose its tail.
        for chunk in ids.chunks(MAX_BATCH) {
            resolved.extend(self.fetch_with_retry(chunk).await?);
        }
        Ok(assemble(entries, &resolved))
    }

    async fn fetch_with_retry(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, WireMessageCreated>, HydrateError> {
        let mut last = String::new();
        for attempt in 1..=FETCH_MAX_ATTEMPTS {
            match self.fetch(ids).await {
                Ok(found) => return Ok(found),
                Err(error) => {
                    ws_metrics::stage_error(STAGE_HYDRATE, error.is_timeout);
                    tracing::warn!(attempt, of = FETCH_MAX_ATTEMPTS, count = ids.len(), error = %error.message, "hydrate call failed");
                    last = error.message;
                }
            }
            if attempt < FETCH_MAX_ATTEMPTS {
                tokio::time::sleep(retry_delay(attempt, jitter())).await;
            }
        }
        ws_metrics::stage_terminal(STAGE_HYDRATE);
        Err(HydrateError::Failed(last))
    }

    async fn fetch(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, WireMessageCreated>, FetchError> {
        let mut request = self
            .client
            .post(format!("{}/internal/messages/hydrate", self.base_url))
            .header("Content-Type", "application/json")
            .body(serde_json::json!({ "messageIds": ids }).to_string());
        if !self.token.is_empty() {
            request = request.header("X-Internal-Token", &self.token);
        }
        let response = request.send().await.map_err(|error| FetchError {
            is_timeout: error.is_timeout(),
            message: error.to_string(),
        })?;
        if response.status().as_u16() >= 400 {
            return Err(FetchError {
                is_timeout: false,
                message: format!("hydrate non-2xx: status {}", response.status().as_u16()),
            });
        }
        response.json().await.map_err(|error| FetchError {
            is_timeout: error.is_timeout(),
            message: error.to_string(),
        })
    }
}

struct FetchError {
    is_timeout: bool,
    message: String,
}

fn jitter() -> f64 {
    bliss_auth::resilience::random_fraction()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{Event, try_compact};

    const EID_1: &str = "11111111-1111-4111-8111-111111111111";
    const MID_1: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const EID_2: &str = "22222222-2222-4222-8222-222222222222";
    const MID_2: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

    fn compact(event_id: &str, message_id: &str) -> Vec<u8> {
        let event = Event {
            kind: "message.created".to_owned(),
            event_id: event_id.to_owned(),
            message_id: message_id.to_owned(),
            ..Event::default()
        };
        try_compact(&event, b"stripped")
    }

    fn message(id: &str, body: &str) -> WireMessageCreated {
        WireMessageCreated {
            org_id: "org".to_owned(),
            client_msg_id: format!("client-{id}"),
            conversation_id: "conv".to_owned(),
            message_id: id.to_owned(),
            seq: 7,
            sender_id: "s".to_owned(),
            recipient_id: "r".to_owned(),
            body: body.to_owned(),
            occurred_at: "2026-01-01T00:00:00Z".to_owned(),
            ..WireMessageCreated::default()
        }
    }

    #[test]
    fn only_compact_references_are_looked_up() {
        let entries = vec![
            br#"{"type":"message.read"}"#.to_vec(),
            compact(EID_1, MID_1),
            compact(EID_2, MID_2),
        ];
        assert_eq!(reference_ids(&entries), [MID_1, MID_2]);
        assert!(reference_ids(&[b"{}".to_vec()]).is_empty());
    }

    #[test]
    fn entries_come_back_in_order_with_plain_events_untouched_and_event_ids_taken_from_the_reference()
     {
        let plain = br#"{"type":"message.read","eventId":"p"}"#.to_vec();
        let entries = vec![compact(EID_1, MID_1), plain.clone(), compact(EID_2, MID_2)];
        let mut resolved = HashMap::new();
        // The server's own eventId/type must be ignored.
        let mut first = message(MID_1, "one");
        first.event_id = "SERVER-SAYS-THIS".to_owned();
        first.event_type = "wrong".to_owned();
        resolved.insert(MID_1.to_owned(), first);
        resolved.insert(MID_2.to_owned(), message(MID_2, "two"));
        let out = assemble(entries, &resolved);
        assert_eq!(out.len(), 3);
        let first: serde_json::Value = serde_json::from_slice(&out[0]).unwrap();
        assert_eq!(first["type"], "message.created");
        assert_eq!(first["eventId"], EID_1);
        assert_eq!(first["body"], "one");
        assert_eq!(out[1], plain);
        let third: serde_json::Value = serde_json::from_slice(&out[2]).unwrap();
        assert_eq!(third["eventId"], EID_2);
        assert_eq!(third["messageId"], MID_2);
    }

    #[test]
    fn a_message_the_server_no_longer_has_is_dropped_not_an_error() {
        let entries = vec![compact(EID_1, MID_1), compact(EID_2, MID_2)];
        let mut resolved = HashMap::new();
        resolved.insert(MID_2.to_owned(), message(MID_2, "two"));
        let out = assemble(entries, &resolved);
        assert_eq!(out.len(), 1);
        assert!(String::from_utf8_lossy(&out[0]).contains(EID_2));
    }

    #[test]
    fn required_client_fields_are_always_serialized_and_optional_ones_are_omitted_when_empty() {
        let mut found = message(MID_1, "hi");
        found.event_type = "message.created".to_owned();
        found.event_id = EID_1.to_owned();
        let json: serde_json::Value = serde_json::to_value(&found).unwrap();
        let object = json.as_object().unwrap();
        for required in [
            "type",
            "eventId",
            "orgId",
            "clientMsgId",
            "conversationId",
            "messageId",
            "isThreadRoot",
            "seq",
            "senderId",
            "recipientId",
            "body",
            "occurredAt",
        ] {
            assert!(
                object.contains_key(required),
                "{required} must always be present"
            );
        }
        for omitted in [
            "threadId",
            "parentMessageId",
            "kind",
            "origin",
            "replyToId",
            "isForward",
            "forwardPlatform",
        ] {
            assert!(
                !object.contains_key(omitted),
                "{omitted} is omitted when empty"
            );
        }
        found.is_forward = true;
        found.thread_id = "t".to_owned();
        let json: serde_json::Value = serde_json::to_value(&found).unwrap();
        assert_eq!(json["isForward"], true);
        assert_eq!(json["threadId"], "t");
    }

    #[test]
    fn the_servers_response_decodes_with_missing_and_null_fields_as_zero_values() {
        let body =
            format!(r#"{{"{MID_1}":{{"orgId":"o","body":null,"seq":3,"extra":"ignored"}}}}"#);
        let resolved: HashMap<String, WireMessageCreated> = serde_json::from_str(&body).unwrap();
        let found = &resolved[MID_1];
        assert_eq!(found.org_id, "o");
        assert_eq!(found.body, "");
        assert_eq!(found.seq, 3);
        assert_eq!(found.client_msg_id, "");
    }
}
