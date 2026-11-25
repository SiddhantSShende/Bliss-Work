//! Key material types. Secrets are zeroized on drop and never `Debug`-printed.

use std::fmt;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::error::CryptoError;

pub const DEK_LEN: usize = 32;

/// A per-org 32-byte AES-256 data-encryption key.
#[derive(Clone)]
pub struct Dek(Zeroizing<[u8; DEK_LEN]>);

impl Dek {
    /// A fresh key from the operating system's CSPRNG.
    pub fn generate() -> Result<Self, CryptoError> {
        let mut k = Zeroizing::new([0u8; DEK_LEN]);
        getrandom::fill(&mut *k)
            .map_err(|_| CryptoError::Config("operating system RNG unavailable".into()))?;
        Ok(Self(k))
    }

    /// Exactly 32 bytes. The Python implementation would also accept 16- or 24-byte
    /// keys (silently selecting AES-128/192); every key this system has ever stored
    /// is 32 bytes, so anything else is corruption and is refused.
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        let arr: [u8; DEK_LEN] = bytes.try_into().ok()?;
        Some(Self(Zeroizing::new(arr)))
    }

    pub fn as_bytes(&self) -> &[u8; DEK_LEN] {
        &self.0
    }
}

impl fmt::Debug for Dek {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Dek(<redacted>)")
    }
}

/// The HMAC key behind blind indexes. At least 32 bytes.
#[derive(Clone)]
pub struct BlindIndexKey(Zeroizing<Vec<u8>>);

impl BlindIndexKey {
    /// From raw key bytes (>= 32), as `Cryptor(kek, key)` requires.
    pub fn from_raw(bytes: &[u8]) -> Result<Self, CryptoError> {
        if bytes.len() < 32 {
            return Err(CryptoError::Config(
                "DATA_BLIND_INDEX_KEY must be >= 32 bytes".into(),
            ));
        }
        Ok(Self(Zeroizing::new(bytes.to_vec())))
    }

    /// From the configured secret string, exactly as `build_cryptor` does:
    /// `SHA-256(secret.encode("utf-8"))`. Changing this would change every blind
    /// index in the database.
    pub fn from_secret(secret: &str) -> Self {
        Self(Zeroizing::new(Sha256::digest(secret.as_bytes()).to_vec()))
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for BlindIndexKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BlindIndexKey(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dek_debug_never_prints_bytes() {
        let d = Dek::from_slice(&[0xAB; 32]).unwrap();
        assert_eq!(format!("{d:?}"), "Dek(<redacted>)");
        assert!(!format!("{d:#?}").to_lowercase().contains("ab"));
    }

    #[test]
    fn dek_must_be_exactly_32_bytes() {
        for n in [0usize, 16, 24, 31, 33, 64] {
            assert!(Dek::from_slice(&vec![1u8; n]).is_none(), "{n}");
        }
        assert!(Dek::from_slice(&[1u8; 32]).is_some());
    }

    #[test]
    fn generated_keys_are_distinct() {
        assert_ne!(
            Dek::generate().unwrap().as_bytes(),
            Dek::generate().unwrap().as_bytes()
        );
    }

    #[test]
    fn blind_index_key_length_rule_and_derivation() {
        assert!(BlindIndexKey::from_raw(b"short").is_err());
        assert!(BlindIndexKey::from_raw(&[0u8; 31]).is_err());
        assert!(BlindIndexKey::from_raw(&[0u8; 32]).is_ok());
        // SHA-256("abc"), the standard test vector.
        let k = BlindIndexKey::from_secret("abc");
        assert_eq!(
            k.as_bytes(),
            [
                0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
                0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
                0xf2, 0x00, 0x15, 0xad
            ]
        );
        assert_eq!(format!("{k:?}"), "BlindIndexKey(<redacted>)");
    }
}
