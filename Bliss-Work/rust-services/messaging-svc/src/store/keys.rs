//! `org_keys` administration (`internal/store/keys.go`): DEK rotation for `POST /internal/keys/rotate/{orgId}`.
//! The envelope, AAD and key versioning are NOT touched (BW2-03 boundary: `crypto_boundary`). The first-key creation
//! path is inside `bliss_crypto` (see the blockers in `crypto_boundary`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use uuid::Uuid;

use super::Store;
use crate::apierror::StoreError;
use crate::crypto_boundary;

impl Store {
    /// `RotateOrgDEK`: `(oldVersion, newVersion)`. New writes use the new generation at once; existing ciphertext keeps
    /// decrypting through its embedded `key_version`. The in-process cache is published by `bliss-crypto` only when
    /// this transaction commits (a rolled-back rotation leaves the cache untouched).
    pub async fn rotate_org_dek(&self, org: Uuid) -> Result<(i64, i64), StoreError> {
        let mut tx = self.begin_org(org).await?;
        let versions = crypto_boundary::rotate(&self.cryptor, &mut tx, &org.to_string()).await?;
        tx.commit().await?;
        Ok(versions)
    }

    /// `PurgeOrgDEKs`: drop every cached plaintext DEK this process holds for the org (after its `org_keys` rows were
    /// deleted), so a crypto-shredded org stops decrypting from memory at once.
    pub fn purge_org_deks(&self, org: Uuid) {
        self.cryptor.purge_org(&org.to_string());
    }
}
