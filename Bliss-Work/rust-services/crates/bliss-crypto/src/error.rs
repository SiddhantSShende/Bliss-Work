//! Errors. Every message is a fixed string plus, at most, an org id and a key
//! version: never plaintext, key bytes, a token, a Vault URL, or a library error's
//! text (which can embed any of those). Decryption failures are deliberately
//! indistinguishable from one another (no padding/tag oracle).

use std::fmt;

/// A failure reading or writing the wrapped-DEK store. The text is chosen by the
/// store implementation and must not contain bound values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreError(pub String);

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreError {}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CryptoError {
    /// Misconfiguration (missing passphrase/salt, short blind-index key, unwired KMS
    /// backend, ...). Raised at construction, never on the data path.
    #[error("{0}")]
    Config(String),
    #[error("ciphertext too short")]
    CiphertextTooShort,
    #[error("unknown ciphertext format {0}")]
    UnknownFormat(u8),
    /// The 2-byte header cannot hold this key version. Checked before any nonce is
    /// generated or any cipher runs, so a wrapped version can never be stamped.
    #[error("key version {0} does not fit the ciphertext header")]
    KeyVersionOutOfRange(i64),
    /// Authentication failed, the ciphertext was malformed, or the plaintext was not
    /// UTF-8. Never says which.
    #[error("decrypt failed")]
    DecryptFailed,
    #[error("DEK unwrap failed")]
    UnwrapFailed,
    /// No DEK row for this org and version: the org was crypto-shredded, or the
    /// ciphertext belongs to another service's key space.
    #[error("no DEK for org {org} version {version} (crypto-shredded?)")]
    NoDek { org: String, version: i64 },
    #[error(
        "decrypt_batch_cached: DEK for org {org} version {version} is not warm - call warm_dek_versions() first while a connection is still open"
    )]
    DekNotWarm { org: String, version: i64 },
    /// The key service failed. `unavailable` separates "retry when it is back"
    /// (unreachable, timing out, sealed, rejecting our credentials) from "this
    /// ciphertext can never be used" - the distinction Go's `ErrUnavailable` makes.
    #[error("vault transit/{op} failed{}", fmt_status(*status))]
    Kms {
        op: &'static str,
        status: Option<u16>,
        unavailable: bool,
    },
    #[error("DEK store: {0}")]
    Store(StoreError),
}

fn fmt_status(status: Option<u16>) -> String {
    status.map(|s| format!(" status {s}")).unwrap_or_default()
}

impl CryptoError {
    /// True when the failure is about reaching the key service rather than about the
    /// data: a consumer should park the message and retry, not discard it.
    pub fn is_unavailable(&self) -> bool {
        matches!(
            self,
            Self::Kms {
                unavailable: true,
                ..
            }
        )
    }
}

impl From<StoreError> for CryptoError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_the_legacy_texts() {
        assert_eq!(
            CryptoError::CiphertextTooShort.to_string(),
            "ciphertext too short"
        );
        assert_eq!(
            CryptoError::UnknownFormat(9).to_string(),
            "unknown ciphertext format 9"
        );
        assert_eq!(CryptoError::DecryptFailed.to_string(), "decrypt failed");
        assert_eq!(CryptoError::UnwrapFailed.to_string(), "DEK unwrap failed");
        assert_eq!(
            CryptoError::KeyVersionOutOfRange(65536).to_string(),
            "key version 65536 does not fit the ciphertext header"
        );
        assert_eq!(
            CryptoError::NoDek {
                org: "o".into(),
                version: 2
            }
            .to_string(),
            "no DEK for org o version 2 (crypto-shredded?)"
        );
    }

    #[test]
    fn kms_errors_carry_the_status_but_never_an_address_or_token() {
        let e = CryptoError::Kms {
            op: "decrypt",
            status: Some(503),
            unavailable: true,
        };
        assert_eq!(e.to_string(), "vault transit/decrypt failed status 503");
        assert!(e.is_unavailable());
        let e = CryptoError::Kms {
            op: "encrypt",
            status: None,
            unavailable: true,
        };
        assert_eq!(e.to_string(), "vault transit/encrypt failed");
        assert!(
            !CryptoError::Kms {
                op: "decrypt",
                status: Some(400),
                unavailable: false
            }
            .is_unavailable()
        );
        assert!(!CryptoError::DecryptFailed.is_unavailable());
    }
}
