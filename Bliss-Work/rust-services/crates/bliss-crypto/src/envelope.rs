//! The on-disk ciphertext format, byte-for-byte as the Python and Go services write it:
//!
//! ```text
//! 0x01 || key_version (u16, big-endian) || nonce (12 bytes) || AES-256-GCM(ct || tag)
//! ```
//!
//! AAD is the org id (UTF-8), so a row copied into another org does not decrypt.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};

use crate::error::CryptoError;
use crate::key::Dek;

pub const FORMAT_V1: u8 = 0x01;
pub const NONCE_LEN: usize = 12;
pub const HEADER_LEN: usize = 3;
pub const MAX_KEY_VERSION: i64 = 0xFFFF;

/// A ciphertext split into its parts (borrowing the input).
#[derive(Debug, Clone, Copy)]
pub struct Parsed<'a> {
    pub version: u16,
    pub nonce: &'a [u8],
    /// Ciphertext followed by the 16-byte tag.
    pub body: &'a [u8],
}

/// Validate the header exactly as `decrypt` does: length first, then the format byte.
pub fn parse(blob: &[u8]) -> Result<Parsed<'_>, CryptoError> {
    if blob.len() < HEADER_LEN + NONCE_LEN {
        return Err(CryptoError::CiphertextTooShort);
    }
    if blob[0] != FORMAT_V1 {
        return Err(CryptoError::UnknownFormat(blob[0]));
    }
    Ok(Parsed {
        version: u16::from_be_bytes([blob[1], blob[2]]),
        nonce: &blob[HEADER_LEN..HEADER_LEN + NONCE_LEN],
        body: &blob[HEADER_LEN + NONCE_LEN..],
    })
}

/// The key version embedded in a ciphertext, without decrypting it.
pub fn peek_version(blob: &[u8]) -> Result<u16, CryptoError> {
    parse(blob).map(|p| p.version)
}

fn cipher(dek: &Dek) -> Aes256Gcm {
    Aes256Gcm::new(dek.as_bytes().into())
}

fn seal_inner(
    dek: &Dek,
    org_id: &str,
    version: i64,
    nonce: [u8; NONCE_LEN],
    plaintext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let v = u16::try_from(version).map_err(|_| CryptoError::KeyVersionOutOfRange(version))?;
    let ct = cipher(dek)
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: org_id.as_bytes(),
            },
        )
        .map_err(|_| CryptoError::DecryptFailed)?;
    let mut out = Vec::with_capacity(HEADER_LEN + NONCE_LEN + ct.len());
    out.push(FORMAT_V1);
    out.extend_from_slice(&v.to_be_bytes());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Encrypt with a fresh random nonce. The version is validated BEFORE any nonce is
/// generated or any cipher runs.
pub fn seal(
    dek: &Dek,
    org_id: &str,
    version: i64,
    plaintext: &str,
) -> Result<Vec<u8>, CryptoError> {
    if !(0..=MAX_KEY_VERSION).contains(&version) {
        return Err(CryptoError::KeyVersionOutOfRange(version));
    }
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce)
        .map_err(|_| CryptoError::Config("operating system RNG unavailable".into()))?;
    seal_inner(dek, org_id, version, nonce, plaintext.as_bytes())
}

/// Encrypt with a CALLER-CHOSEN nonce. Reusing a nonce under one key destroys GCM's
/// confidentiality and authenticity; this exists only to reproduce the fixed
/// interoperability vectors.
#[cfg(feature = "test-support")]
pub fn seal_with_nonce(
    dek: &Dek,
    org_id: &str,
    version: i64,
    nonce: [u8; NONCE_LEN],
    plaintext: &str,
) -> Result<Vec<u8>, CryptoError> {
    seal_inner(dek, org_id, version, nonce, plaintext.as_bytes())
}

/// Decrypt an already-parsed ciphertext. Any failure (bad tag, wrong key, wrong org,
/// truncated body, non-UTF-8 plaintext) is the same `DecryptFailed`.
pub fn open(dek: &Dek, org_id: &str, parsed: &Parsed<'_>) -> Result<String, CryptoError> {
    let pt = cipher(dek)
        .decrypt(
            Nonce::from_slice(parsed.nonce),
            Payload {
                msg: parsed.body,
                aad: org_id.as_bytes(),
            },
        )
        .map_err(|_| CryptoError::DecryptFailed)?;
    String::from_utf8(pt).map_err(|_| CryptoError::DecryptFailed)
}

/// Parse and decrypt in one step.
pub fn open_blob(dek: &Dek, org_id: &str, blob: &[u8]) -> Result<String, CryptoError> {
    open(dek, org_id, &parse(blob)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> Dek {
        Dek::from_slice(&(0u8..32).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn seal_then_open_round_trips_including_empty_and_unicode() {
        for text in ["", "hello", "ünï日本語😀", &"x".repeat(100_000)] {
            let blob = seal(&key(), "org", 3, text).unwrap();
            assert_eq!(blob[0], FORMAT_V1);
            assert_eq!(peek_version(&blob).unwrap(), 3);
            assert_eq!(open_blob(&key(), "org", &blob).unwrap(), text);
        }
    }

    #[test]
    fn every_encryption_uses_a_fresh_nonce() {
        let a = seal(&key(), "org", 1, "same").unwrap();
        let b = seal(&key(), "org", 1, "same").unwrap();
        assert_ne!(
            a[HEADER_LEN..HEADER_LEN + NONCE_LEN],
            b[HEADER_LEN..HEADER_LEN + NONCE_LEN]
        );
        assert_ne!(a, b);
    }

    #[test]
    fn version_range_is_enforced_before_any_work() {
        assert!(seal(&key(), "o", 0, "x").is_ok());
        assert!(seal(&key(), "o", 65535, "x").is_ok());
        assert_eq!(
            seal(&key(), "o", 65536, "x").unwrap_err(),
            CryptoError::KeyVersionOutOfRange(65536)
        );
        assert_eq!(
            seal(&key(), "o", -1, "x").unwrap_err(),
            CryptoError::KeyVersionOutOfRange(-1)
        );
    }

    #[test]
    fn header_validation_order_matches_decrypt() {
        // too short is reported before the format byte is even looked at
        assert_eq!(
            parse(&[0x02, 0, 0]).unwrap_err(),
            CryptoError::CiphertextTooShort
        );
        assert_eq!(
            parse(&[0u8; 14]).unwrap_err(),
            CryptoError::CiphertextTooShort
        );
        // exactly header+nonce is enough to parse (an empty body then fails authentication)
        let mut min = vec![FORMAT_V1, 0, 1];
        min.extend_from_slice(&[0u8; 12]);
        assert!(parse(&min).is_ok());
        assert_eq!(
            open_blob(&key(), "o", &min).unwrap_err(),
            CryptoError::DecryptFailed
        );
        min[0] = 0x00;
        assert_eq!(parse(&min).unwrap_err(), CryptoError::UnknownFormat(0));
    }

    #[test]
    fn tamper_wrong_org_wrong_key_and_truncation_all_fail_identically() {
        let blob = seal(&key(), "org-a", 1, "secret").unwrap();
        let mut bit = blob.clone();
        *bit.last_mut().unwrap() ^= 1;
        let mut header = blob.clone();
        header[HEADER_LEN] ^= 1; // nonce
        let other = Dek::from_slice(&[9u8; 32]).unwrap();
        let cases: Vec<Result<String, CryptoError>> = vec![
            open_blob(&key(), "org-a", &bit),
            open_blob(&key(), "org-a", &header),
            open_blob(&key(), "org-b", &blob),
            open_blob(&other, "org-a", &blob),
            open_blob(&key(), "org-a", &blob[..blob.len() - 1]),
            open_blob(&key(), "org-a", &blob[..HEADER_LEN + NONCE_LEN + 5]),
        ];
        for c in cases {
            assert_eq!(c.unwrap_err(), CryptoError::DecryptFailed);
        }
    }

    #[test]
    fn authenticated_but_non_utf8_plaintext_is_refused() {
        // A key holder (e.g. a buggy writer) sealed raw bytes that are not UTF-8.
        let blob = seal_inner(&key(), "o", 1, [7u8; 12], &[0xff, 0xfe, 0xfd]).unwrap();
        assert_eq!(
            open_blob(&key(), "o", &blob).unwrap_err(),
            CryptoError::DecryptFailed
        );
    }

    #[test]
    fn an_org_id_is_bound_as_utf8_bytes() {
        let blob = seal(&key(), "ørg-✓", 1, "x").unwrap();
        assert!(open_blob(&key(), "ørg-✓", &blob).is_ok());
        assert!(open_blob(&key(), "org", &blob).is_err());
    }
}
