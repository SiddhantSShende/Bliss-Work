//! Outbound send - one dispatch point for every provider (`app/outbound.py`).
//!
//! Classification is what decides between "give up" (400) and "try again" (502), and whether a
//! failed attempt may be retried at all or must stay claimed for manual review:
//!
//! * `OutboundError { retryable, is_auth_error, ambiguous }` - the provider answered.
//! * everything else (`Http`, `CircuitOpen`, `Decode`) propagates raw so the route can tell "the
//!   provider provably did not act" from "it may have".

use serde_json::Value;

use crate::provider::{
    HttpFailure, ProviderError, ProviderHttp,
    gmail::{self, build_mime},
    microsoft, slack,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundError {
    pub message: String,
    pub retryable: bool,
    /// A provider 401 at send time: the caller re-arms `token_expires_at` so the refresh worker
    /// renews the token on its next sweep.
    pub is_auth_error: bool,
    pub ambiguous: bool,
}

impl OutboundError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
            is_auth_error: false,
            ambiguous: false,
        }
    }
    fn retryable(message: impl Into<String>) -> Self {
        Self {
            retryable: true,
            ..Self::new(message)
        }
    }
    fn auth(message: impl Into<String>) -> Self {
        Self {
            retryable: true,
            is_auth_error: true,
            ..Self::new(message)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SendFailure {
    /// No outbound path for this provider.
    Unsupported(String),
    Outbound(OutboundError),
    CircuitOpen(String),
    /// A raw transport/status failure from the provider call.
    Http(HttpFailure),
    /// A request was issued and the answer was unusable: the outcome is unknown.
    Decode(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendResult {
    pub external_id: Option<String>,
    /// `message` for chat platforms, `email` for mail.
    pub kind: &'static str,
}

pub const DEFAULT_SUBJECT: &str = "Message from BlissWork";

fn external_id(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Fold the provider errors the legacy lets propagate raw.
fn passthrough(error: ProviderError) -> SendFailure {
    match error {
        ProviderError::CircuitOpen(m) => SendFailure::CircuitOpen(m),
        ProviderError::Http(failure) => SendFailure::Http(failure),
        ProviderError::Decode(m) => SendFailure::Decode(m),
        // Variants every adapter maps before reaching here; kept total so a future one cannot
        // be silently treated as "nothing sent".
        other => SendFailure::Decode(other.to_string()),
    }
}

pub async fn send_via_connection(
    http: &ProviderHttp,
    provider: &str,
    token: &str,
    target: &str,
    text: &str,
    subject: Option<&str>,
) -> Result<SendResult, SendFailure> {
    match provider {
        "slack" => send_slack(http, token, target, text).await,
        "gmail" => send_gmail(http, token, target, text, subject).await,
        "teams" => send_teams(http, token, target, text).await,
        other => Err(SendFailure::Unsupported(format!(
            "outbound send not supported for {other}"
        ))),
    }
}

async fn send_slack(
    http: &ProviderHttp,
    token: &str,
    target: &str,
    text: &str,
) -> Result<SendResult, SendFailure> {
    match slack::post_message(http, token, target, text).await {
        Ok(res) => Ok(SendResult {
            external_id: external_id(&res, "ts"),
            kind: "message",
        }),
        Err(ProviderError::RateLimited { message, .. }) => {
            Err(SendFailure::Outbound(OutboundError::retryable(message)))
        }
        Err(ProviderError::Definitive(message)) => {
            Err(SendFailure::Outbound(OutboundError::new(message)))
        }
        Err(other) => Err(passthrough(other)),
    }
}

async fn send_gmail(
    http: &ProviderHttp,
    token: &str,
    target: &str,
    text: &str,
    subject: Option<&str>,
) -> Result<SendResult, SendFailure> {
    // `subject or DEFAULT_SUBJECT`: an empty subject is replaced too.
    let subject = subject.filter(|s| !s.is_empty()).unwrap_or(DEFAULT_SUBJECT);
    let raw = match build_mime(target, subject, text) {
        Ok(raw) => raw,
        // Header validation fails before any network I/O and identically on every retry: a
        // definitive refusal, not an unclassified crash that would leave the claim stuck.
        Err(error) => {
            return Err(SendFailure::Outbound(OutboundError::new(format!(
                "invalid message: {error}"
            ))));
        }
    };
    match gmail::send_message(http, token, &raw, None).await {
        Ok(res) => Ok(SendResult {
            external_id: external_id(&res, "id"),
            kind: "email",
        }),
        Err(ProviderError::Auth(m)) => Err(SendFailure::Outbound(OutboundError::auth(m))),
        Err(ProviderError::RateLimited { message, .. }) => {
            Err(SendFailure::Outbound(OutboundError::retryable(message)))
        }
        Err(ProviderError::Definitive(m)) => Err(SendFailure::Outbound(OutboundError::new(m))),
        Err(other) => Err(passthrough(other)),
    }
}

async fn send_teams(
    http: &ProviderHttp,
    token: &str,
    target: &str,
    text: &str,
) -> Result<SendResult, SendFailure> {
    match microsoft::send_chat_message(http, token, target, text).await {
        Ok(res) => Ok(SendResult {
            external_id: external_id(&res, "id"),
            kind: "message",
        }),
        Err(ProviderError::Auth(m)) => Err(SendFailure::Outbound(OutboundError::auth(m))),
        Err(ProviderError::AmbiguousDelivery(m)) => Err(SendFailure::Outbound(OutboundError {
            ambiguous: true,
            ..OutboundError::new(m)
        })),
        Err(ProviderError::RateLimited { message, .. }) => {
            Err(SendFailure::Outbound(OutboundError::retryable(message)))
        }
        Err(ProviderError::Definitive(m)) => Err(SendFailure::Outbound(OutboundError::new(m))),
        Err(other) => Err(passthrough(other)),
    }
}
