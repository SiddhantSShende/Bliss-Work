//! OAuth app credentials (`app/app_credentials.py`, `app_credentials_views.py`).
//!
//! Google credentials may be configured per org (with a server-environment fallback);
//! Microsoft credentials are always the centrally configured app. This module is the only
//! place that reads or writes `provider_app_credentials`.
//!
//! SECURITY: every statement carries an explicit `org_id = $n` predicate in addition to
//! row-level security, because the OAuth callback's state lookup runs in the system scope.

use bliss_db::Tx;
use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use crate::app::{IntegrationCryptor, internal};
use crate::provider::{VENDORS, providers_for};
use bliss_error::ApiError;

/// Server-configured (environment) OAuth apps.
#[derive(Clone, Debug, Default)]
pub struct ServerCreds {
    pub google_client_id: String,
    pub google_client_secret: String,
    pub ms_client_id: String,
    pub ms_client_secret: String,
    pub ms_tenant: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppCredentials {
    pub client_id: String,
    pub client_secret: String,
    pub tenant: Option<String>,
    pub pubsub_topic: Option<String>,
    pub id: Option<Uuid>,
}

impl ServerCreds {
    pub fn fallback(&self, vendor: &str) -> Option<AppCredentials> {
        if vendor == "google"
            && !self.google_client_id.is_empty()
            && !self.google_client_secret.is_empty()
        {
            return Some(AppCredentials {
                client_id: self.google_client_id.clone(),
                client_secret: self.google_client_secret.clone(),
                tenant: None,
                pubsub_topic: None,
                id: None,
            });
        }
        if vendor == "microsoft"
            && !self.ms_client_id.is_empty()
            && !self.ms_client_secret.is_empty()
        {
            return Some(AppCredentials {
                client_id: self.ms_client_id.clone(),
                client_secret: self.ms_client_secret.clone(),
                tenant: Some(if self.ms_tenant.is_empty() {
                    "common".to_owned()
                } else {
                    self.ms_tenant.clone()
                }),
                pubsub_topic: None,
                id: None,
            });
        }
        None
    }
}

/// SQL fragment: a timestamptz as Python's `datetime.isoformat()` of a UTC-aware value
/// (microseconds omitted when zero, `+00:00` suffix).
pub fn iso(column: &str) -> String {
    format!(
        "to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS') \
         || CASE WHEN (date_part('microseconds', {column})::bigint % 1000000) = 0 THEN '' \
            ELSE to_char({column} AT TIME ZONE 'UTC', '.US') END || '+00:00'"
    )
}

async fn decrypt(
    cryptor: &IntegrationCryptor,
    tx: &mut Tx,
    org: &str,
    blob: Option<Vec<u8>>,
) -> Result<Option<String>, ApiError> {
    cryptor
        .decrypt(tx, org, blob.as_deref())
        .await
        .map_err(|e| internal("credential decrypt", e))
}

/// Resolve the credentials for (org, vendor). Microsoft never reads an org row; Google uses its
/// org row, then the server environment. A row that cannot be decrypted to non-empty values
/// falls back to the environment rather than producing an authorize URL with no client id.
pub async fn load(
    cryptor: &IntegrationCryptor,
    tx: &mut Tx,
    server: &ServerCreds,
    org: Uuid,
    vendor: &str,
) -> Result<Option<AppCredentials>, ApiError> {
    if vendor == "microsoft" {
        return Ok(server.fallback(vendor));
    }
    let row = sqlx::query(
        "SELECT id, client_id_enc, client_secret_enc, tenant, pubsub_topic \
         FROM provider_app_credentials WHERE org_id = $1 AND vendor = $2",
    )
    .bind(org)
    .bind(vendor)
    .fetch_optional(tx.conn())
    .await
    .map_err(|e| internal("credential lookup", e))?;
    let Some(row) = row else {
        return Ok(server.fallback(vendor));
    };
    from_row(cryptor, tx, server, org, vendor, &row, true).await
}

/// The exact credential row an existing connection was pinned to (refresh of connections created
/// before Microsoft credentials became central, so tokens stay paired with their issuer).
pub async fn load_by_id(
    cryptor: &IntegrationCryptor,
    tx: &mut Tx,
    org: Uuid,
    credential_id: Uuid,
) -> Result<Option<AppCredentials>, ApiError> {
    let row = sqlx::query(
        "SELECT id, client_id_enc, client_secret_enc, tenant, pubsub_topic \
         FROM provider_app_credentials WHERE org_id = $1 AND id = $2",
    )
    .bind(org)
    .bind(credential_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|e| internal("credential lookup", e))?;
    let Some(row) = row else { return Ok(None) };
    from_row(cryptor, tx, &ServerCreds::default(), org, "", &row, false).await
}

async fn from_row(
    cryptor: &IntegrationCryptor,
    tx: &mut Tx,
    server: &ServerCreds,
    org: Uuid,
    vendor: &str,
    row: &sqlx::postgres::PgRow,
    env_fallback: bool,
) -> Result<Option<AppCredentials>, ApiError> {
    let org_text = org.to_string();
    let cid: Vec<u8> = row.try_get(1).map_err(|e| internal("credential row", e))?;
    let sec: Vec<u8> = row.try_get(2).map_err(|e| internal("credential row", e))?;
    let client_id = decrypt(cryptor, tx, &org_text, Some(cid))
        .await?
        .unwrap_or_default();
    let client_secret = decrypt(cryptor, tx, &org_text, Some(sec))
        .await?
        .unwrap_or_default();
    if client_id.is_empty() || client_secret.is_empty() {
        return Ok(if env_fallback {
            server.fallback(vendor)
        } else {
            None
        });
    }
    Ok(Some(AppCredentials {
        client_id,
        client_secret,
        tenant: row.try_get(3).map_err(|e| internal("credential row", e))?,
        pubsub_topic: row.try_get(4).map_err(|e| internal("credential row", e))?,
        id: Some(row.try_get(0).map_err(|e| internal("credential row", e))?),
    }))
}

/// Create or replace an org's app credentials (re-saving is the rotation path).
#[allow(clippy::too_many_arguments)]
pub async fn save(
    cryptor: &IntegrationCryptor,
    tx: &mut Tx,
    org: Uuid,
    vendor: &str,
    client_id: &str,
    client_secret: &str,
    user: Uuid,
    tenant: Option<&str>,
    pubsub_topic: Option<&str>,
) -> Result<Uuid, ApiError> {
    let org_text = org.to_string();
    let cid_enc = cryptor
        .encrypt(tx, &org_text, Some(client_id))
        .await
        .map_err(|e| internal("credential encrypt", e))?;
    let sec_enc = cryptor
        .encrypt(tx, &org_text, Some(client_secret))
        .await
        .map_err(|e| internal("credential encrypt", e))?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO provider_app_credentials \
         (id, org_id, vendor, client_id_enc, client_secret_enc, tenant, pubsub_topic, created_by, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8) \
         ON CONFLICT (org_id, vendor) DO UPDATE SET \
            client_id_enc = EXCLUDED.client_id_enc, client_secret_enc = EXCLUDED.client_secret_enc, \
            tenant = EXCLUDED.tenant, pubsub_topic = EXCLUDED.pubsub_topic, \
            updated_by = EXCLUDED.updated_by, updated_at = now() \
         RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(org)
    .bind(vendor)
    .bind(cid_enc)
    .bind(sec_enc)
    .bind(tenant)
    .bind(pubsub_topic)
    .bind(user)
    .fetch_one(tx.conn())
    .await
    .map_err(|e| internal("credential save", e))?;
    Ok(id)
}

/// Remove an org's credentials. Existing connections are deliberately left alone.
pub async fn delete(tx: &mut Tx, org: Uuid, vendor: &str) -> Result<bool, ApiError> {
    let result =
        sqlx::query("DELETE FROM provider_app_credentials WHERE org_id = $1 AND vendor = $2")
            .bind(org)
            .bind(vendor)
            .execute(tx.conn())
            .await
            .map_err(|e| internal("credential delete", e))?;
    Ok(result.rows_affected() > 0)
}

/// One vendor's OAuth-app setup. NEVER includes the secret. Field order is the response order.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppCredentialOut {
    pub vendor: String,
    pub configured: bool,
    pub source: Option<String>,
    pub client_id: String,
    pub tenant: Option<String>,
    pub pubsub_topic: Option<String>,
    pub updated_at: Option<String>,
    pub providers: Vec<String>,
    pub redirect_uris: Vec<String>,
}

pub fn redirect_uris(public_base_url: &str, vendor: &str) -> Vec<String> {
    let base = public_base_url.trim_end_matches('/');
    providers_for(vendor)
        .into_iter()
        .map(|p| format!("{base}/ext/{p}/oauth/callback"))
        .collect()
}

pub async fn describe_all(
    cryptor: &IntegrationCryptor,
    tx: &mut Tx,
    server: &ServerCreds,
    public_base_url: &str,
    org: Uuid,
) -> Result<Vec<AppCredentialOut>, ApiError> {
    let sql = format!(
        "SELECT vendor, client_id_enc, tenant, pubsub_topic, {} FROM provider_app_credentials WHERE org_id = $1",
        iso("updated_at")
    );
    let rows = sqlx::query(&sql)
        .bind(org)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| internal("credential describe", e))?;
    let org_text = org.to_string();
    let mut by_vendor = std::collections::HashMap::new();
    for row in rows {
        let vendor: String = row.try_get(0).map_err(|e| internal("credential row", e))?;
        by_vendor.insert(vendor, row);
    }
    let mut out = Vec::new();
    for vendor in VENDORS {
        let providers: Vec<String> = providers_for(vendor)
            .iter()
            .map(|p| (*p).to_owned())
            .collect();
        let redirect = redirect_uris(public_base_url, vendor);
        let fallback = server.fallback(vendor);
        let from_server = |fallback: &Option<AppCredentials>| AppCredentialOut {
            vendor: vendor.to_owned(),
            configured: fallback.is_some(),
            source: fallback.as_ref().map(|_| "server".to_owned()),
            client_id: fallback
                .as_ref()
                .map(|f| f.client_id.clone())
                .unwrap_or_default(),
            tenant: fallback.as_ref().and_then(|f| f.tenant.clone()),
            pubsub_topic: None,
            updated_at: None,
            providers: providers.clone(),
            redirect_uris: redirect.clone(),
        };
        if vendor == "microsoft" {
            out.push(from_server(&fallback));
            continue;
        }
        match by_vendor.get(vendor) {
            Some(row) => {
                let cid: Vec<u8> = row.try_get(1).map_err(|e| internal("credential row", e))?;
                let client_id = decrypt(cryptor, tx, &org_text, Some(cid)).await?;
                out.push(AppCredentialOut {
                    vendor: vendor.to_owned(),
                    configured: true,
                    source: Some("org".to_owned()),
                    client_id: client_id.unwrap_or_default(),
                    tenant: row.try_get(2).map_err(|e| internal("credential row", e))?,
                    pubsub_topic: row.try_get(3).map_err(|e| internal("credential row", e))?,
                    updated_at: row.try_get(4).map_err(|e| internal("credential row", e))?,
                    providers,
                    redirect_uris: redirect,
                });
            }
            None => out.push(from_server(&fallback)),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_fallback_requires_both_halves_and_defaults_the_tenant() {
        let mut server = ServerCreds {
            google_client_id: "g".into(),
            ..ServerCreds::default()
        };
        assert!(server.fallback("google").is_none());
        server.google_client_secret = "s".into();
        assert!(server.fallback("google").is_some());
        server.ms_client_id = "m".into();
        server.ms_client_secret = "s".into();
        assert_eq!(
            server.fallback("microsoft").unwrap().tenant.as_deref(),
            Some("common")
        );
        assert!(server.fallback("slack").is_none());
    }

    #[test]
    fn redirect_uris_are_the_exact_provider_callbacks() {
        assert_eq!(
            redirect_uris("https://app.example/", "google"),
            vec!["https://app.example/ext/gmail/oauth/callback"]
        );
        assert_eq!(
            redirect_uris("https://app.example", "microsoft"),
            vec!["https://app.example/ext/teams/oauth/callback"]
        );
    }
}
