//! Key-encryption-key providers: wrap and unwrap a per-org DEK.

use std::future::Future;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use zeroize::Zeroizing;

use crate::envelope::NONCE_LEN;
use crate::error::CryptoError;
use crate::key::Dek;

// Argon2id parameters for the DEV master KEK. Pinned, and identical in the Python and
// Go services, so a passphrase yields the same KEK across restarts and languages.
const KDF_TIME_COST: u32 = 3;
const KDF_MEMORY_KIB: u32 = 64 * 1024;
const KDF_PARALLELISM: u32 = 4;
const KDF_LEN: usize = 32;

/// Wraps and unwraps a per-org DEK. `version` lets the KEK itself rotate.
///
/// The methods are async because the production provider performs network I/O; the
/// dev provider is CPU-only and completes without ever yielding.
pub trait KekProvider: Send + Sync + 'static {
    fn wrap(
        &self,
        org_id: &str,
        dek: &Dek,
    ) -> impl Future<Output = Result<(Vec<u8>, i64), CryptoError>> + Send;
    fn unwrap(
        &self,
        org_id: &str,
        wrapped: &[u8],
        version: i64,
    ) -> impl Future<Output = Result<Dek, CryptoError>> + Send;
}

/// Local/dev KEK: one master key derived from a passphrase via Argon2id. The wrapped
/// DEK is `nonce(12) || AES-256-GCM(dek)` under that key with AAD = org id.
/// NOT for production - production wraps DEKs through Vault Transit.
pub struct DevKekProvider {
    kek: Zeroizing<[u8; KDF_LEN]>,
    version: i64,
}

impl std::fmt::Debug for DevKekProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DevKekProvider(<redacted>)")
    }
}

impl DevKekProvider {
    /// Derives the KEK (64 MiB, 3 passes: deliberately slow - do this once at startup).
    pub fn new(passphrase: &str, salt: &[u8], version: i64) -> Result<Self, CryptoError> {
        if passphrase.is_empty() || salt.len() < 16 {
            return Err(CryptoError::Config(
                "DATA_MASTER_PASSPHRASE/SALT not configured".into(),
            ));
        }
        let params = Params::new(
            KDF_MEMORY_KIB,
            KDF_TIME_COST,
            KDF_PARALLELISM,
            Some(KDF_LEN),
        )
        .map_err(|_| CryptoError::Config("invalid Argon2 parameters".into()))?;
        let mut kek = Zeroizing::new([0u8; KDF_LEN]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(passphrase.as_bytes(), salt, &mut *kek)
            .map_err(|_| CryptoError::Config("Argon2 key derivation failed".into()))?;
        Ok(Self { kek, version })
    }

    /// The derived KEK, for the interoperability test against the fixed vector only.
    #[cfg(feature = "test-support")]
    pub fn kek_bytes_for_tests(&self) -> &[u8; KDF_LEN] {
        &self.kek
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new((&*self.kek).into())
    }

    fn wrap_with_nonce(
        &self,
        org_id: &str,
        dek: &Dek,
        nonce: [u8; NONCE_LEN],
    ) -> Result<Vec<u8>, CryptoError> {
        let ct = self
            .cipher()
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: dek.as_bytes(),
                    aad: org_id.as_bytes(),
                },
            )
            .map_err(|_| CryptoError::UnwrapFailed)?;
        let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// Deterministic wrap for the fixed vector. Never use outside tests.
    #[cfg(feature = "test-support")]
    pub fn wrap_with_nonce_for_tests(
        &self,
        org_id: &str,
        dek: &Dek,
        nonce: [u8; NONCE_LEN],
    ) -> Result<Vec<u8>, CryptoError> {
        self.wrap_with_nonce(org_id, dek, nonce)
    }

    pub fn unwrap_sync(&self, org_id: &str, wrapped: &[u8]) -> Result<Dek, CryptoError> {
        if wrapped.len() < NONCE_LEN {
            return Err(CryptoError::UnwrapFailed);
        }
        let (nonce, ct) = wrapped.split_at(NONCE_LEN);
        let pt = Zeroizing::new(
            self.cipher()
                .decrypt(
                    Nonce::from_slice(nonce),
                    Payload {
                        msg: ct,
                        aad: org_id.as_bytes(),
                    },
                )
                .map_err(|_| CryptoError::UnwrapFailed)?,
        );
        Dek::from_slice(&pt).ok_or(CryptoError::UnwrapFailed)
    }
}

impl KekProvider for DevKekProvider {
    async fn wrap(&self, org_id: &str, dek: &Dek) -> Result<(Vec<u8>, i64), CryptoError> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce)
            .map_err(|_| CryptoError::Config("operating system RNG unavailable".into()))?;
        Ok((self.wrap_with_nonce(org_id, dek, nonce)?, self.version))
    }

    async fn unwrap(
        &self,
        org_id: &str,
        wrapped: &[u8],
        _version: i64,
    ) -> Result<Dek, CryptoError> {
        self.unwrap_sync(org_id, wrapped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SALT: &[u8] = b"unit-test-salt-0123456789abcdef";

    fn kek() -> DevKekProvider {
        DevKekProvider::new("unit-test-passphrase", SALT, 1).unwrap()
    }

    #[tokio::test]
    async fn wrap_unwrap_round_trips_and_reports_the_kek_version() {
        let k = DevKekProvider::new("unit-test-passphrase", SALT, 4).unwrap();
        let dek = Dek::generate().unwrap();
        let (wrapped, version) = k.wrap("org-a", &dek).await.unwrap();
        assert_eq!(version, 4);
        assert_eq!(wrapped.len(), NONCE_LEN + 32 + 16);
        assert_ne!(&wrapped[NONCE_LEN..NONCE_LEN + 32], dek.as_bytes());
        assert_eq!(
            k.unwrap("org-a", &wrapped, version)
                .await
                .unwrap()
                .as_bytes(),
            dek.as_bytes()
        );
    }

    #[tokio::test]
    async fn the_org_id_is_the_aad_so_a_copied_row_does_not_unwrap() {
        let k = kek();
        let (wrapped, v) = k.wrap("org-a", &Dek::generate().unwrap()).await.unwrap();
        assert_eq!(
            k.unwrap("org-b", &wrapped, v).await.unwrap_err(),
            CryptoError::UnwrapFailed
        );
    }

    #[tokio::test]
    async fn a_different_passphrase_or_salt_cannot_unwrap() {
        let (wrapped, v) = kek().wrap("o", &Dek::generate().unwrap()).await.unwrap();
        let other_pass = DevKekProvider::new("a-totally-different-passphrase", SALT, 1).unwrap();
        let other_salt = DevKekProvider::new(
            "unit-test-passphrase",
            b"a-totally-different-salt-0123456789",
            1,
        )
        .unwrap();
        assert!(other_pass.unwrap("o", &wrapped, v).await.is_err());
        assert!(other_salt.unwrap("o", &wrapped, v).await.is_err());
    }

    #[test]
    fn construction_fails_closed_on_missing_secrets() {
        assert!(matches!(
            DevKekProvider::new("", SALT, 1),
            Err(CryptoError::Config(_))
        ));
        assert!(matches!(
            DevKekProvider::new("pp", b"too-short", 1),
            Err(CryptoError::Config(_))
        ));
        assert!(matches!(
            DevKekProvider::new("pp", &[0u8; 15], 1),
            Err(CryptoError::Config(_))
        ));
        assert!(DevKekProvider::new("pp", &[0u8; 16], 1).is_ok());
    }

    #[test]
    fn malformed_wrapped_deks_are_rejected_safely() {
        let k = kek();
        for w in [
            vec![],
            vec![1u8; 11],
            vec![1u8; 12],
            vec![1u8; 12 + 16],
            vec![1u8; 100],
        ] {
            assert_eq!(
                k.unwrap_sync("o", &w).unwrap_err(),
                CryptoError::UnwrapFailed
            );
        }
    }

    #[test]
    fn debug_output_never_reveals_the_kek() {
        assert_eq!(format!("{:?}", kek()), "DevKekProvider(<redacted>)");
    }
}
