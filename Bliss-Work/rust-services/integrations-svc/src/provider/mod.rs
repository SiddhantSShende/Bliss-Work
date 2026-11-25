//! Provider registry and outbound transport, ported from `app/providers/`.
//!
//! Only providers the legacy service actually implements exist here:
//!
//! * `slack`  - token-paste (bot token + signing secret); `auth.test`, `auth.revoke`,
//!   `chat.postMessage`.
//! * `gmail`  - OAuth2 authorization-code + PKCE; Gmail send; Google token revoke.
//! * `teams`  - OAuth2 authorization-code + PKCE (Microsoft identity platform); Graph chat send.
//!
//! WhatsApp was removed from the legacy service (commit 645535ed) and the inbound webhook
//! receiver went with Hub Mentions (7add122b); neither is reimplemented.

pub mod gmail;
pub mod http;
pub mod microsoft;
pub mod oauth;
pub mod slack;

pub use http::{Endpoints, HttpFailure, ProviderError, ProviderHttp};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthKind {
    TokenPaste,
    Oauth2Code,
}

#[derive(Clone, Copy, Debug)]
pub struct ProviderField {
    pub key: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct ProviderSpec {
    pub name: &'static str,
    pub label: &'static str,
    pub auth_kind: AuthKind,
    pub primary_field: Option<&'static str>,
    pub fields: &'static [ProviderField],
    pub default_scopes: &'static [&'static str],
}

static SLACK_FIELDS: [ProviderField; 2] = [
    ProviderField { key: "botToken" },
    ProviderField {
        key: "signingSecret",
    },
];

pub fn get_provider(name: &str) -> Option<ProviderSpec> {
    match name {
        "slack" => Some(ProviderSpec {
            name: "slack",
            label: "Slack",
            auth_kind: AuthKind::TokenPaste,
            primary_field: Some("botToken"),
            fields: &SLACK_FIELDS,
            default_scopes: &["chat:write", "channels:read", "users:read", "im:history"],
        }),
        "gmail" => Some(ProviderSpec {
            name: "gmail",
            label: "Gmail",
            auth_kind: AuthKind::Oauth2Code,
            primary_field: None,
            fields: &[],
            default_scopes: &[
                "https://www.googleapis.com/auth/gmail.send",
                "https://www.googleapis.com/auth/gmail.readonly",
            ],
        }),
        "teams" => Some(ProviderSpec {
            name: "teams",
            label: "Microsoft Teams",
            auth_kind: AuthKind::Oauth2Code,
            primary_field: None,
            fields: &[],
            default_scopes: &["Chat.ReadWrite", "offline_access"],
        }),
        _ => None,
    }
}

/// provider -> vendor (only OAuth providers have one).
pub fn vendor_for(provider: &str) -> Option<&'static str> {
    match provider {
        "gmail" => Some("google"),
        "teams" => Some("microsoft"),
        _ => None,
    }
}

pub const VENDORS: [&str; 2] = ["google", "microsoft"];

/// providers a vendor's credentials unlock, sorted.
pub fn providers_for(vendor: &str) -> Vec<&'static str> {
    match vendor {
        "google" => vec!["gmail"],
        "microsoft" => vec!["teams"],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_contains_exactly_the_legacy_providers() {
        for name in ["slack", "gmail", "teams"] {
            assert!(get_provider(name).is_some(), "{name}");
        }
        for name in ["whatsapp", "google", "microsoft", "", "SLACK"] {
            assert!(get_provider(name).is_none(), "{name}");
        }
        assert_eq!(vendor_for("gmail"), Some("google"));
        assert_eq!(vendor_for("teams"), Some("microsoft"));
        assert_eq!(vendor_for("slack"), None);
    }
}
