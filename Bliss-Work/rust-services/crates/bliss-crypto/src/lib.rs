//! Application-layer at-rest column encryption.
//!
//! Byte-compatible with `services/shared/crypto/crypto.py` (Python) and
//! `services/messaging-svc/internal/crypto/crypto.go` (Go): a row written by any of
//! the three is readable by the others. The format, the Argon2id parameters, the
//! AAD rule and the blind-index construction are fixed by data already in production
//! and are checked against the committed interoperability vectors and against the
//! real Python implementation (see `tests/` and `tests/interop/`).
//!
//! * [`envelope`] - `0x01 || key_version(u16 BE) || nonce(12) || AES-256-GCM(ct||tag)`, AAD = org id
//! * [`kek`] - wrapping a per-org DEK under a KEK (Argon2id dev provider)
//! * [`blind`] - `HMAC-SHA256(key, strip(lower(value)))` for equality lookups
//!
//! No custom cryptographic algorithm is implemented here: AES-GCM, Argon2id, HMAC and
//! SHA-256 all come from the RustCrypto crates.

pub mod blind;
pub mod cryptor;
pub mod envelope;
pub mod error;
pub mod kek;
pub mod key;
pub mod metrics;
#[cfg(feature = "postgres")]
pub mod pg;
pub mod store;
mod unicode_pin;

/// The Unicode version of the legacy interpreter whose `str.lower()` the blind index reproduces.
pub use unicode_pin::UNICODE_VERSION as LEGACY_UNICODE_VERSION;
pub mod vault;

pub use blind::blind_index;
pub use cryptor::{Cryptor, DEFAULT_CACHE_TTL};
pub use error::{CryptoError, StoreError};
pub use kek::{DevKekProvider, KekProvider};
pub use key::{BlindIndexKey, Dek};
pub use store::{DekStore, SettleHook, TxId};
pub use vault::VaultTransitKekProvider;
