//! TURN/STUN credentials for WebRTC calls, the port of `services/ws-gateway/internal/server/turn.go`.
//!
//! coturn REST API (`use-auth-secret`): the static secret never leaves the server; a client gets a short-lived
//! username `"<expiryUnix>:<userId>"` and credential `base64(HMAC-SHA1(secret, username))`. HMAC-SHA1 is
//! mandated by coturn, not a choice made here.
//!
//! Environment (read once at startup): `TURN_SECRET`, `TURN_URLS`, `STUN_URLS` (comma-separated). With no TURN
//! secret or URL the endpoint still answers 200 with STUN only (or an empty list) so calls degrade gracefully;
//! `ws_turn_credentials_total{turn="unavailable"}` is what makes a relay-less deployment visible, since every
//! client behind a symmetric NAT fails to connect while the API looks perfectly healthy.
//!
//! STATUS: written without a compiler; never compiled or executed.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::hmac;
use serde_json::{Value, json};

/// How long a minted TURN credential stays valid. The client re-fetches before placing a call.
pub const TTL_SECONDS: i64 = 3600;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnConfig {
    pub secret: String,
    pub turn_urls: Vec<String>,
    pub stun_urls: Vec<String>,
}

/// Comma-separated list; entries trimmed, empty ones dropped (`splitList`).
pub fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

impl TurnConfig {
    pub fn from_env() -> Self {
        let get = |name: &str| std::env::var(name).unwrap_or_default();
        Self {
            secret: get("TURN_SECRET"),
            turn_urls: split_list(&get("TURN_URLS")),
            stun_urls: split_list(&get("STUN_URLS")),
        }
    }

    /// Whether a relay is actually on offer, not just whether the request succeeds.
    pub fn relay_offered(&self) -> bool {
        !self.secret.is_empty() && !self.turn_urls.is_empty()
    }

    /// The `{"iceServers": [...], "ttl": 3600}` body for `user_id`, and whether a relay was offered.
    pub fn ice_servers(&self, user_id: &str, now_unix: i64) -> (Value, bool) {
        let mut servers: Vec<Value> = Vec::with_capacity(2);
        if !self.stun_urls.is_empty() {
            servers.push(json!({ "urls": self.stun_urls }));
        }
        let offered = self.relay_offered();
        if offered {
            let username = format!("{}:{user_id}", now_unix + TTL_SECONDS);
            let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, self.secret.as_bytes());
            let credential = STANDARD.encode(hmac::sign(&key, username.as_bytes()).as_ref());
            servers.push(json!({
                "urls": self.turn_urls,
                "username": username,
                "credential": credential,
            }));
        }
        (
            json!({ "iceServers": servers, "ttl": TTL_SECONDS }),
            offered,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(secret: &str, turn: &[&str], stun: &[&str]) -> TurnConfig {
        TurnConfig {
            secret: secret.to_owned(),
            turn_urls: turn.iter().map(|u| (*u).to_owned()).collect(),
            stun_urls: stun.iter().map(|u| (*u).to_owned()).collect(),
        }
    }

    #[test]
    fn lists_are_trimmed_and_blank_entries_dropped() {
        assert_eq!(split_list(" a , ,b,, c "), ["a", "b", "c"]);
        assert!(split_list("").is_empty());
        assert!(split_list(" , ").is_empty());
    }

    #[test]
    fn the_credential_is_the_coturn_rest_hmac_sha1_of_the_username() {
        // Independently computed: HMAC-SHA1("secret", "3601:user-1"), base64.
        let (body, offered) =
            config("secret", &["turn:t.example:3478"], &[]).ice_servers("user-1", 1);
        assert!(offered);
        let server = &body["iceServers"][0];
        assert_eq!(server["username"], "3601:user-1");
        let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, b"secret");
        let expected = STANDARD.encode(hmac::sign(&key, b"3601:user-1").as_ref());
        assert_eq!(server["credential"], expected);
        assert_eq!(server["urls"], json!(["turn:t.example:3478"]));
        assert_eq!(body["ttl"], 3600);
        // SHA-1 MACs are 20 bytes -> 28 base64 chars with one '=' pad.
        assert_eq!(expected.len(), 28);
    }

    #[test]
    fn known_hmac_sha1_vector() {
        // RFC 2202 test case 2: key "Jefe", data "what do ya want for nothing?".
        let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, b"Jefe");
        let tag = hmac::sign(&key, b"what do ya want for nothing?");
        let hex: String = tag.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79");
    }

    #[test]
    fn stun_only_when_no_relay_is_configured_and_it_is_counted_as_unavailable() {
        let (body, offered) = config("", &["turn:t"], &["stun:s"]).ice_servers("u", 0);
        assert!(!offered, "a TURN url without a secret is no relay");
        assert_eq!(body["iceServers"], json!([{"urls": ["stun:s"]}]));
        let (body, offered) = config("secret", &[], &["stun:s"]).ice_servers("u", 0);
        assert!(!offered, "a secret without a TURN url is no relay");
        assert_eq!(body["iceServers"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn nothing_configured_is_an_empty_list_not_an_error() {
        let (body, offered) = TurnConfig::default().ice_servers("u", 0);
        assert!(!offered);
        assert_eq!(body, json!({"iceServers": [], "ttl": 3600}));
    }

    #[test]
    fn stun_comes_first_then_the_relay_and_the_stun_entry_carries_no_credential() {
        let (body, offered) = config("s", &["turn:t"], &["stun:s"]).ice_servers("u", 10);
        assert!(offered);
        let servers = body["iceServers"].as_array().unwrap();
        assert_eq!(servers.len(), 2);
        assert!(servers[0].get("username").is_none());
        assert!(servers[0].get("credential").is_none());
        assert_eq!(servers[1]["username"], "3610:u");
    }
}
