//! The outbound side of the internal push, the port of `internal/push/push.go` `Client`.
//!
//! One POST of a batch of per-user deliveries to a gateway node's `/internal/push`, authenticated with the
//! shared token, the caller role header and (when a signing key is configured) a fresh Ed25519 credential
//! bound to the exact body sent. The receiving side is `push.rs`.
//!
//! Retry classification ([`PushError::retryable`]) matches Go: a transport failure, 429 or 5xx is worth
//! repeating; a build/sign failure or any other status is not.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::push::{CALLER_HEADER, PATH, PUSH_JWT_HEADER, SigningKey, TOKEN_HEADER, mint_push_jwt};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE_BYTES: usize = 64 << 10;

/// One user's copy of an event. `payload` is shared by every delivery of the event (never copied per
/// recipient: a 20,000-member channel would otherwise allocate the event 20,000 times).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub user_id: String,
    #[serde(serialize_with = "serialize_shared_payload")]
    pub payload: Arc<RawValue>,
}

/// `Arc<T>: Serialize` needs serde's `rc` feature, which the workspace does not enable; serialize the
/// shared raw JSON through the reference instead so no manifest change is needed.
fn serialize_shared_payload<S: serde::Serializer>(
    payload: &Arc<RawValue>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serde::Serialize::serialize(&**payload, serializer)
}

#[derive(Serialize)]
struct Batch<'a> {
    deliveries: &'a [Delivery],
}

/// The node's answer: how many of the batch it had a socket for.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
pub struct PushResult {
    #[serde(default)]
    pub accepted: usize,
    #[serde(default)]
    pub missing: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum PushError {
    /// Could not even build or sign the request; repeating cannot help.
    #[error("{0}")]
    Permanent(String),
    #[error("push to {addr}: {message}")]
    Transport { addr: String, message: String },
    #[error("push to {addr}: status {status}")]
    Status { addr: String, status: u16 },
}

impl PushError {
    /// Worth repeating: a transport failure, 429 or any 5xx.
    pub fn retryable(&self) -> bool {
        match self {
            PushError::Permanent(_) => false,
            PushError::Transport { .. } => true,
            PushError::Status { status, .. } => *status == 429 || *status >= 500,
        }
    }

    /// Went past a deadline rather than failing outright (the `timeout` kind of `ws_stage_errors_total`).
    pub fn is_timeout(&self) -> bool {
        matches!(self, PushError::Transport { message, .. } if message.contains("timed out"))
    }
}

pub struct PushClient {
    http: reqwest::Client,
    token: String,
    caller: String,
    signing_key: Option<Arc<SigningKey>>,
}

impl PushClient {
    pub fn new(
        token: impl Into<String>,
        caller: impl Into<String>,
        signing_key: Option<Arc<SigningKey>>,
    ) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .pool_max_idle_per_host(32)
            .pool_idle_timeout(Duration::from_secs(90))
            .build()
            .map_err(|error| format!("push http client: {error}"))?;
        Ok(Self {
            http,
            token: token.into(),
            caller: caller.into(),
            signing_key,
        })
    }

    /// Send one batch to the node at `addr` (a base URL).
    pub async fn push(&self, addr: &str, deliveries: &[Delivery]) -> Result<PushResult, PushError> {
        if deliveries.is_empty() {
            return Ok(PushResult::default());
        }
        let count = deliveries.len();
        // The credential is bound to the EXACT bytes sent, so serialize once and send those bytes.
        let body = serde_json::to_vec(&Batch { deliveries })
            .map_err(|error| PushError::Permanent(format!("push: marshal: {error}")))?;
        let mut request = self
            .http
            .post(format!("{}{PATH}", addr.trim_end_matches('/')))
            .header("Content-Type", "application/json")
            .header(TOKEN_HEADER, &self.token)
            .header(CALLER_HEADER, &self.caller);
        if let Some(key) = &self.signing_key {
            // Fresh per request, never cached (30 s life, single use at the gateway).
            let jwt = mint_push_jwt(&self.caller, key, &body)
                .map_err(|error| PushError::Permanent(format!("push: mint credential: {error}")))?;
            request = request.header(PUSH_JWT_HEADER, jwt);
        }
        let response = request
            .body(body)
            .send()
            .await
            .map_err(|error| PushError::Transport {
                addr: addr.to_owned(),
                message: if error.is_timeout() {
                    "timed out".to_owned()
                } else {
                    error.to_string()
                },
            })?;
        let status = response.status();
        if status.as_u16() != 200 {
            return Err(PushError::Status {
                addr: addr.to_owned(),
                status: status.as_u16(),
            });
        }
        // A body that cannot be read or parsed is not a failure: the node answered 200, so treat the whole
        // batch as accepted (Go does the same).
        let bytes = response.bytes().await.unwrap_or_default();
        let limited = &bytes[..bytes.len().min(MAX_RESPONSE_BYTES)];
        Ok(serde_json::from_slice(limited).unwrap_or(PushResult {
            accepted: count,
            missing: 0,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delivery(user: &str, payload: &str) -> Delivery {
        Delivery {
            user_id: user.to_owned(),
            payload: Arc::from(RawValue::from_string(payload.to_owned()).unwrap()),
        }
    }

    #[test]
    fn the_batch_wire_form_is_camel_case_with_a_verbatim_payload() {
        let shared = delivery("u1", r#"{"type":"x","n":1.50}"#);
        let two = Delivery {
            user_id: "u2".into(),
            payload: Arc::clone(&shared.payload),
        };
        let body = serde_json::to_string(&Batch {
            deliveries: &[shared, two],
        })
        .unwrap();
        assert_eq!(
            body,
            r#"{"deliveries":[{"userId":"u1","payload":{"type":"x","n":1.50}},{"userId":"u2","payload":{"type":"x","n":1.50}}]}"#
        );
    }

    #[test]
    fn retry_classification_matches_go() {
        let status = |status| PushError::Status {
            addr: "a".into(),
            status,
        };
        assert!(status(429).retryable());
        assert!(status(500).retryable());
        assert!(status(503).retryable());
        assert!(!status(400).retryable());
        assert!(!status(401).retryable());
        assert!(!status(403).retryable());
        assert!(
            PushError::Transport {
                addr: "a".into(),
                message: "reset".into()
            }
            .retryable()
        );
        assert!(!PushError::Permanent("sign".into()).retryable());
    }

    #[test]
    fn a_node_answer_decodes_and_defaults() {
        assert_eq!(
            serde_json::from_str::<PushResult>(r#"{"accepted":3,"missing":1}"#).unwrap(),
            PushResult {
                accepted: 3,
                missing: 1
            }
        );
        assert_eq!(
            serde_json::from_str::<PushResult>("{}").unwrap(),
            PushResult::default()
        );
    }
}
