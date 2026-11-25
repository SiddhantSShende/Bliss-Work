//! Shared application state and the column-encryption types.
//!
//! `crypto.cryptor()` of the legacy service is a process-wide singleton built at startup from the
//! settings (`init_cryptor`): per-org DEK wrapped by a KEK (`dev` Argon2id provider or Vault Transit),
//! blind index key `SHA-256(DATA_BLIND_INDEX_KEY)`, DEK cache TTL `DATA_DEK_CACHE_TTL_SECONDS`.
//! Here it is [`AuthCryptor`] = `Cryptor<AnyKek, PgDekStore>` inside [`AppState`]; its context type is
//! `bliss_db::Tx`, so encrypt/decrypt always run inside an org-scoped (or system) transaction.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::time::Duration;

use bliss_auth::jwks::{HttpJwksFetcher, JwksCache};
use bliss_authz::AuthzGuard;
use bliss_crypto::key::Dek;
use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{
    BlindIndexKey, CryptoError, Cryptor, DevKekProvider, KekProvider, VaultTransitKekProvider,
};
use bliss_db::Db;
use bliss_redis::Redis;
use metrics_exporter_prometheus::PrometheusHandle;

use crate::authz_publish::Publisher;
use crate::config::Settings;
use crate::keys::SigningKeys;
use crate::password::HashParams;
use crate::ratelimit::RateLimiter;

/// The configured KEK provider (`DATA_KEK_PROVIDER` = `dev` | `kms`).
pub enum AnyKek {
    Dev(DevKekProvider),
    Vault(VaultTransitKekProvider),
}

impl KekProvider for AnyKek {
    async fn wrap(&self, org_id: &str, dek: &Dek) -> Result<(Vec<u8>, i64), CryptoError> {
        match self {
            Self::Dev(k) => k.wrap(org_id, dek).await,
            Self::Vault(k) => k.wrap(org_id, dek).await,
        }
    }

    async fn unwrap(&self, org_id: &str, wrapped: &[u8], version: i64) -> Result<Dek, CryptoError> {
        match self {
            Self::Dev(k) => k.unwrap(org_id, wrapped, version).await,
            Self::Vault(k) => k.unwrap(org_id, wrapped, version).await,
        }
    }
}

pub type AuthCryptor = Cryptor<AnyKek, PgDekStore>;

/// `crypto.init_cryptor(settings)`: fails fast on a misconfigured KEK / blind-index secret.
pub fn build_cryptor(settings: &Settings) -> Result<AuthCryptor, CryptoError> {
    let kek = match settings.data_kek_provider.as_str() {
        "kms" => AnyKek::Vault(VaultTransitKekProvider::new(
            &settings.data_kms_backend,
            &settings.data_kms_key_id,
            &settings.vault_addr,
            &settings.vault_token,
            settings.data_kek_version,
        )?),
        _ => AnyKek::Dev(DevKekProvider::new(
            &settings.data_master_passphrase,
            settings.data_master_salt.as_bytes(),
            settings.data_kek_version,
        )?),
    };
    Ok(Cryptor::new(
        kek,
        PgDekStore,
        BlindIndexKey::from_secret(&settings.data_blind_index_key),
        Duration::from_secs_f64(settings.data_dek_cache_ttl_seconds.max(0.0)),
    ))
}

#[derive(Clone)]
pub struct AppState {
    pub settings: Arc<Settings>,
    pub db: Db,
    pub cryptor: Arc<AuthCryptor>,
    pub keys: Arc<SigningKeys>,
    pub jwks: Arc<JwksCache<HttpJwksFetcher>>,
    pub guard: Arc<AuthzGuard<Redis>>,
    pub publisher: Arc<Publisher>,
    pub limiter: Arc<RateLimiter>,
    pub captcha: Arc<crate::captcha::Store>,
    pub metrics: PrometheusHandle,
    pub hash_params: HashParams,
    pub http: reqwest::Client,
    /// Read-only telemetrydb/billingdb pools for the `/admin/v1` read models (`adminsrc`).
    pub admin: Arc<crate::adminsrc::AdminSources>,
}

impl AppState {
    pub fn production(&self) -> bool {
        self.settings.production()
    }
}
