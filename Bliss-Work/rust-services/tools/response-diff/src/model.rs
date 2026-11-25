//! On-disk representation of one recorded HTTP exchange (a "golden file").

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Bodies up to this size are stored inline (base64) so they can be compared
/// byte-for-byte after the fact. Larger bodies keep only length + digest.
pub const INLINE_BODY_LIMIT: usize = 8 * 1024 * 1024;

/// One header. Names are stored lower-cased; order and duplicates are preserved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

impl Header {
    pub fn new(name: &str, value: &str) -> Self {
        Self {
            name: name.to_ascii_lowercase(),
            value: value.to_owned(),
        }
    }
}

/// A message body: always length + SHA-256, plus the bytes when small enough.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Body {
    pub len: u64,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b64: Option<String>,
}

impl Body {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self::from_bytes_with_limit(bytes, INLINE_BODY_LIMIT)
    }

    pub fn from_bytes_with_limit(bytes: &[u8], inline_limit: usize) -> Self {
        Self {
            len: bytes.len() as u64,
            sha256: sha256_hex(bytes),
            b64: (bytes.len() <= inline_limit).then(|| STANDARD.encode(bytes)),
        }
    }

    /// The body bytes, if they were stored inline. `Err` means the stored base64 is corrupt.
    pub fn bytes(&self) -> Result<Option<Vec<u8>>, base64::DecodeError> {
        self.b64.as_deref().map(|s| STANDARD.decode(s)).transpose()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedRequest {
    pub method: String,
    pub target: String,
    pub headers: Vec<Header>,
    pub body: Body,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedResponse {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<Header>,
    pub body: Body,
}

/// A request and the response it received, from one named implementation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exchange {
    pub scenario: String,
    /// Free-form label of what produced this, e.g. `python-doc-converter@<image digest>`.
    pub implementation: String,
    /// What was redacted before this exchange was stored (header names, JSON key
    /// paths). Empty when nothing sensitive was present.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redactions: Vec<String>,
    pub request: RecordedRequest,
    pub response: RecordedResponse,
}

impl RecordedResponse {
    /// All values of a header (case-insensitive name), in order.
    pub fn header_values(&self, name: &str) -> Vec<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .filter(|h| h.name == name)
            .map(|h| h.value.as_str())
            .collect()
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_round_trips_and_digest_is_stable() {
        let b = Body::from_bytes(b"hello");
        assert_eq!(b.len, 5);
        assert_eq!(
            b.sha256,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(b.bytes().unwrap().unwrap(), b"hello");
    }

    #[test]
    fn oversized_body_keeps_only_digest() {
        let b = Body::from_bytes_with_limit(&[7u8; 100], 10);
        assert_eq!(b.len, 100);
        assert!(b.b64.is_none());
        assert!(b.bytes().unwrap().is_none());
    }

    #[test]
    fn header_names_are_lowercased() {
        assert_eq!(Header::new("Content-Type", "x").name, "content-type");
    }
}
