//! BW2-03 BOUNDARY: the at-rest cryptography of messaging-svc. Everything that encrypts or decrypts a message
//! body, thread preview, dead-letter payload or key lives behind this module so that the OPEN decision (and the
//! still-missing Go<->Rust<->Python interoperability corpus) can be closed without touching the stores.
//!
//! Contract ported EXACTLY, not redesigned (`internal/crypto/crypto.go`, `bliss-crypto`):
//! * ciphertext `0x01 || key_version(u16 BE) || nonce(12) || AES-256-GCM(ct||tag)`, AAD = org id (UTF-8);
//! * per-org 32-byte DEK in `org_keys` (`key_version`, `wrapped_dek`, `retired_at`), lazily created, lazily rotated;
//! * KEK: `DATA_KEK_PROVIDER=dev` (Argon2id from `DATA_MASTER_PASSPHRASE` + `DATA_MASTER_SALT`, version
//!   `DATA_KEK_VERSION`) or `kms` + `vault-transit` (`DATA_KMS_KEY_ID`, `VAULT_ADDR`, `VAULT_TOKEN`); aws-kms and
//!   gcp-kms fail closed at construction (the Go code does the same);
//! * DEK cache TTL `DATA_DEK_CACHE_TTL_SECONDS` (default 300 s).
//!
//! Nothing here changes the envelope, the AAD, the key versioning or token/refresh behaviour.
//!
//! EXACT BLOCKERS (do not treat as proven):
//! 1. No Go<->Rust differential corpus has been run (BW2-03 "Crypto interoperability proof still required").
//! 2. First-key creation: Go commits the first DEK on its OWN connection and serialises with
//!    `pg_advisory_xact_lock(hashtextextended('org_dek_rotate:'||org, 0))`; `bliss_crypto::pg::PgDekStore` creates it in the
//!    caller's transaction (cached only on commit) with `hashtext`. Two implementations running together do not share
//!    a lock key. Rust-only fleets are unaffected; a mixed Go+Rust rollout needs the shared-crate option requested in
//!    `REQUESTS.md`.
//! 3. `Cryptor` needs a blind-index key the messaging service never uses; a fixed non-secret placeholder is passed
//!    (`blind_index` is never called here).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{
    BlindIndexKey, CryptoError, Cryptor, Dek, DevKekProvider, KekProvider, VaultTransitKekProvider,
};
use bliss_db::Tx;

use crate::config::DataConfig;

/// The KEK providers the Go `crypto.Build` accepts.
pub enum MessagingKek {
    Dev(DevKekProvider),
    Vault(VaultTransitKekProvider),
}

impl KekProvider for MessagingKek {
    async fn wrap(&self, org_id: &str, dek: &Dek) -> Result<(Vec<u8>, i64), CryptoError> {
        match self {
            Self::Dev(provider) => provider.wrap(org_id, dek).await,
            Self::Vault(provider) => provider.wrap(org_id, dek).await,
        }
    }

    async fn unwrap(&self, org_id: &str, wrapped: &[u8], version: i64) -> Result<Dek, CryptoError> {
        match self {
            Self::Dev(provider) => provider.unwrap(org_id, wrapped, version).await,
            Self::Vault(provider) => provider.unwrap(org_id, wrapped, version).await,
        }
    }
}

/// The process-wide cryptor; its context type is the tenant/system-scoped `bliss_db::Tx`.
pub type MessagingCryptor = Cryptor<MessagingKek, PgDekStore>;

/// `crypto.Build`: fails closed (a misconfigured KMS never silently falls back to the dev KEK).
pub fn build(data: &DataConfig) -> Result<MessagingCryptor, CryptoError> {
    let kek = if data.kek_provider == "kms" {
        MessagingKek::Vault(VaultTransitKekProvider::new(
            &data.kms_backend,
            &data.kms_key_id,
            &data.vault_addr,
            &data.vault_token,
            data.kek_version,
        )?)
    } else {
        MessagingKek::Dev(DevKekProvider::new(
            &data.master_passphrase,
            data.master_salt.as_bytes(),
            data.kek_version,
        )?)
    };
    let ttl = if data.dek_cache_ttl_seconds > 0.0 {
        Duration::from_secs_f64(data.dek_cache_ttl_seconds)
    } else {
        bliss_crypto::DEFAULT_CACHE_TTL
    };
    Ok(Cryptor::new(
        kek,
        PgDekStore,
        BlindIndexKey::from_secret("messaging-svc-does-not-use-blind-indexes"),
        ttl,
    ))
}

/// Encrypt a body for `org` inside the caller's transaction (`s.crypto.Encrypt(ctx, tx, orgID, body)`).
pub async fn encrypt(
    cryptor: &MessagingCryptor,
    tx: &mut Tx,
    org: &str,
    plaintext: &str,
) -> Result<Vec<u8>, CryptoError> {
    cryptor
        .encrypt(tx, org, Some(plaintext))
        .await?
        .ok_or(CryptoError::UnwrapFailed)
}

/// Decrypt a column that holds either ciphertext (`*_enc`) or legacy plaintext (the pre-0006 `body` column).
pub async fn decrypt_column(
    cryptor: &MessagingCryptor,
    tx: &mut Tx,
    org: &str,
    enc: Option<&[u8]>,
    plain: Option<String>,
) -> Result<String, CryptoError> {
    match enc {
        Some(blob) => Ok(cryptor
            .decrypt(tx, org, Some(blob))
            .await?
            .unwrap_or_default()),
        None => Ok(plain.unwrap_or_default()),
    }
}

/// `RotateOrgDEK`: rotate in the caller's transaction; the caller invalidates the cache only AFTER commit
/// (the shared cryptor drops its provisional key itself when the `Tx` settles, see `bliss-crypto` README).
pub async fn rotate(
    cryptor: &MessagingCryptor,
    tx: &mut Tx,
    org: &str,
) -> Result<(i64, i64), CryptoError> {
    cryptor.rotate_dek(tx, org).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DEV_PASSPHRASE, DEV_SALT};

    fn data(provider: &str) -> DataConfig {
        DataConfig {
            kek_provider: provider.to_owned(),
            master_passphrase: DEV_PASSPHRASE.to_owned(),
            master_salt: DEV_SALT.to_owned(),
            kek_version: 1,
            dek_cache_ttl_seconds: 300.0,
            kms_backend: "vault-transit".to_owned(),
            kms_key_id: String::new(),
            vault_addr: String::new(),
            vault_token: String::new(),
        }
    }

    #[test]
    fn kms_without_a_key_id_fails_closed() {
        assert!(build(&data("kms")).is_err());
    }

    #[test]
    fn dev_provider_builds() {
        assert!(build(&data("dev")).is_ok());
    }
}
