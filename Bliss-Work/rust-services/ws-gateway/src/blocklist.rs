//! Call-block check, the port of `internal/blocklist/blocklist.go`.
//!
//! Before relaying call signalling between two users the gateway asks messaging-svc whether either has blocked
//! the other: `GET /internal/calls/blocked?orgId=..&userA=..&userB=..` with `X-Internal-Token`. The answer is
//! `{"blocked": bool}`. Any failure is an ERROR (the caller decides the fail posture: it must not guess).
//! 2 s timeout.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use serde::Deserialize;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum BlocklistError {
    #[error("blocklist check: {0}")]
    Transport(String),
    #[error("blocklist check: status {0}")]
    Status(u16),
}

#[derive(Deserialize)]
struct BlockedResponse {
    #[serde(default)]
    blocked: bool,
}

pub struct BlocklistClient {
    base_url: String,
    token: String,
    http: reqwest::Client,
}

/// The request URL, query values percent-encoded.
pub fn blocked_url(base_url: &str, org_id: &str, user_a: &str, user_b: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("orgId", org_id)
        .append_pair("userA", user_a)
        .append_pair("userB", user_b)
        .finish();
    format!(
        "{}/internal/calls/blocked?{query}",
        base_url.trim_end_matches('/')
    )
}

impl BlocklistClient {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|error| format!("blocklist http client: {error}"))?;
        Ok(Self {
            base_url: base_url.into(),
            token: token.into(),
            http,
        })
    }

    pub async fn is_blocked(
        &self,
        org_id: &str,
        user_a: &str,
        user_b: &str,
    ) -> Result<bool, BlocklistError> {
        let mut request = self
            .http
            .get(blocked_url(&self.base_url, org_id, user_a, user_b));
        if !self.token.is_empty() {
            request = request.header("X-Internal-Token", &self.token);
        }
        let response = request
            .send()
            .await
            .map_err(|error| BlocklistError::Transport(error.to_string()))?;
        if response.status().as_u16() != 200 {
            return Err(BlocklistError::Status(response.status().as_u16()));
        }
        let body: BlockedResponse = response
            .json()
            .await
            .map_err(|error| BlocklistError::Transport(error.to_string()))?;
        Ok(body.blocked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_url_carries_the_three_ids_percent_encoded() {
        assert_eq!(
            blocked_url("http://messaging-svc:8004/", "o 1", "a&b", "c"),
            "http://messaging-svc:8004/internal/calls/blocked?orgId=o+1&userA=a%26b&userB=c"
        );
    }

    #[test]
    fn a_missing_blocked_field_reads_as_not_blocked() {
        assert!(
            !serde_json::from_str::<BlockedResponse>("{}")
                .unwrap()
                .blocked
        );
        assert!(
            serde_json::from_str::<BlockedResponse>(r#"{"blocked":true}"#)
                .unwrap()
                .blocked
        );
    }
}
