//! OAuth token-refresh worker (`app/refresh_worker.py`).
//!
//! Periodically refreshes OAuth access tokens (Gmail / Teams) before they expire. A definitive
//! refresh failure (revoked grant -> `invalid_grant`) flips the connection to `status = 'error'`
//! with a `last_error` the UI surfaces so the user can reconnect.
//!
//! Concurrency protection (the rotating-refresh-token race): each connection is CLAIMED with a
//! single `UPDATE ... WHERE refresh_claimed_at IS NULL OR stale RETURNING`, so two replicas never
//! both call the provider for the same connection. Microsoft rotates the refresh token on use;
//! the second caller would get `invalid_grant` and wrongly mark a healthy connection errored. The
//! claim is a short transaction committed BEFORE the network call; the provider call holds no
//! database connection; the result is applied only if the row is still the same credential
//! generation (`refresh_token_enc = <the ciphertext this attempt started from>`), so a disconnect
//! or reconnect that happened mid-call is never resurrected or overwritten.

use std::sync::Arc;
use std::time::Duration;

use bliss_db::system::SystemPurpose;
use bliss_db::{Db, OrgId, Tenant};
use serde_json::Value;
use sqlx::Row;
use tokio::sync::{Semaphore, watch};
use uuid::Uuid;

use crate::app::IntegrationCryptor;
use crate::creds::{self, ServerCreds};
use crate::provider::oauth::{self, ConfigCreds};
use crate::provider::{ProviderError, ProviderHttp, vendor_for};

pub const INTERVAL: Duration = Duration::from_secs(60);
pub const WINDOW_MINUTES: i32 = 10;
pub const BATCH: i64 = 50;
pub const CONCURRENCY: usize = 5;
const OAUTH_PROVIDERS: [&str; 2] = ["gmail", "teams"];
const PERSIST_ATTEMPTS: u32 = 3;
const PERSIST_BACKOFF: Duration = Duration::from_millis(500);

#[derive(Clone)]
pub struct RefreshWorker {
    pub db: Db,
    pub cryptor: Arc<IntegrationCryptor>,
    pub http: Arc<ProviderHttp>,
    pub server_creds: Arc<ServerCreds>,
}

struct Due {
    id: Uuid,
    org: Uuid,
    provider: String,
}

#[derive(Debug, thiserror::Error)]
pub enum RefreshError {
    #[error("database: {0}")]
    Database(String),
    #[error("crypto: {0}")]
    Crypto(String),
}

fn db(e: impl std::fmt::Display) -> RefreshError {
    RefreshError::Database(e.to_string())
}

impl RefreshWorker {
    pub fn spawn(self, mut shutdown: watch::Receiver<bool>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            tracing::info!("refresh_worker_started");
            while !*shutdown.borrow() {
                if let Err(error) = self.refresh_due().await {
                    tracing::error!(error = %error, "refresh_worker_error");
                }
                tokio::select! {
                    _ = tokio::time::sleep(INTERVAL) => {}
                    _ = shutdown.changed() => {}
                }
            }
            tracing::info!("refresh_worker_stopped");
        })
    }

    /// One sweep: read the due batch, then refresh each connection in its own transactions with at
    /// most `CONCURRENCY` provider calls in flight. Returns how many connections were due.
    pub async fn refresh_due(&self) -> Result<usize, RefreshError> {
        let mut tx = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db)?;
        let rows = sqlx::query(
            "SELECT id, org_id, provider FROM integration_connections \
             WHERE status = 'connected' AND provider = ANY($1) \
               AND refresh_token_enc IS NOT NULL AND token_expires_at IS NOT NULL \
               AND token_expires_at < now() + make_interval(mins => $2) \
               AND (refresh_next_attempt_at IS NULL OR refresh_next_attempt_at <= now()) \
             ORDER BY token_expires_at ASC LIMIT $3",
        )
        .bind(
            OAUTH_PROVIDERS
                .iter()
                .map(|p| (*p).to_owned())
                .collect::<Vec<_>>(),
        )
        .bind(WINDOW_MINUTES)
        .bind(BATCH)
        .fetch_all(tx.conn())
        .await
        .map_err(db)?;
        let mut due = Vec::with_capacity(rows.len());
        for row in &rows {
            due.push(Due {
                id: row.try_get(0).map_err(db)?,
                org: row.try_get(1).map_err(db)?,
                provider: row.try_get(2).map_err(db)?,
            });
        }
        tx.commit().await.map_err(db)?;
        if due.is_empty() {
            return Ok(0);
        }
        tracing::info!(count = due.len(), "refresh_worker_due");
        let count = due.len();
        let semaphore = Arc::new(Semaphore::new(CONCURRENCY));
        let mut tasks = tokio::task::JoinSet::new();
        for item in due {
            let worker = self.clone();
            let semaphore = Arc::clone(&semaphore);
            tasks.spawn(async move {
                let Ok(_permit) = semaphore.acquire().await else { return };
                if let Err(error) = worker.refresh_one(&item).await {
                    // One connection must not block the batch.
                    tracing::error!(connection_id = %item.id, error = %error, "refresh_one_unexpected_error");
                    if let Err(error) = worker.schedule_retry(item.id).await {
                        tracing::error!(connection_id = %item.id, error = %error, "refresh_retry_schedule_failed");
                    }
                }
            });
        }
        while tasks.join_next().await.is_some() {}
        Ok(count)
    }

    /// Back off after a transient failure: `min(3600, 30 * 2^min(failures, 7))` seconds.
    pub async fn schedule_retry(&self, id: Uuid) -> Result<(), RefreshError> {
        let mut tx = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db)?;
        sqlx::query(
            "UPDATE integration_connections SET \
                refresh_failure_count = refresh_failure_count + 1, \
                refresh_next_attempt_at = now() + make_interval( \
                    secs => LEAST(3600.0, 30.0 * power(2.0, LEAST(refresh_failure_count, 7)))::double precision), \
                refresh_claimed_at = NULL, updated_at = now() \
             WHERE id = $1 AND status = 'connected'",
        )
        .bind(id)
        .execute(tx.conn())
        .await
        .map_err(db)?;
        tx.commit().await.map_err(db)
    }

    async fn refresh_one(&self, item: &Due) -> Result<(), RefreshError> {
        // Phase A - claim (short system transaction, committed BEFORE any network call).
        let mut tx = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db)?;
        let claimed = sqlx::query(
            "UPDATE integration_connections SET refresh_claimed_at = now() \
             WHERE id = $1 AND org_id = $2 AND status = 'connected' \
               AND refresh_token_enc IS NOT NULL \
               AND (refresh_next_attempt_at IS NULL OR refresh_next_attempt_at <= now()) \
               AND (refresh_claimed_at IS NULL OR refresh_claimed_at < now() - interval '2 minutes') \
             RETURNING refresh_token_enc, oauth_app_credential_id",
        )
        .bind(item.id)
        .bind(item.org)
        .fetch_optional(tx.conn())
        .await
        .map_err(db)?;
        tx.commit().await.map_err(db)?;
        let Some(claimed) = claimed else {
            tracing::info!(connection_id = %item.id, "refresh_skipped_locked_or_changed");
            return Ok(());
        };
        // The ciphertext is re-read fresh from the claim, never trusted from the batch query.
        let refresh_enc: Vec<u8> = claimed.try_get(0).map_err(db)?;
        let credential_id: Option<Uuid> = claimed.try_get(1).map_err(db)?;
        let org_text = item.org.to_string();

        // Org-scoped transaction for credential lookup and decryption.
        let mut tx = self
            .db
            .begin(Tenant::new(OrgId::new(item.org)))
            .await
            .map_err(db)?;
        let loaded = match credential_id {
            Some(credential) => creds::load_by_id(&self.cryptor, &mut tx, item.org, credential)
                .await
                .map_err(|e| RefreshError::Crypto(e.to_string()))?,
            None => match vendor_for(&item.provider) {
                Some(vendor) => {
                    creds::load(&self.cryptor, &mut tx, &self.server_creds, item.org, vendor)
                        .await
                        .map_err(|e| RefreshError::Crypto(e.to_string()))?
                }
                None => None,
            },
        };
        let config_creds = loaded.as_ref().map(|c| ConfigCreds {
            client_id: &c.client_id,
            client_secret: &c.client_secret,
            tenant: c.tenant.as_deref(),
        });
        let Some(cfg) =
            oauth::config_for(&item.provider, config_creds.as_ref(), &self.http.endpoints)
        else {
            // OAuth app credentials are unavailable: surface it instead of leaving the connection
            // 'connected' while sends fail.
            sqlx::query(
                "UPDATE integration_connections SET status = 'error', refresh_failure_count = 0, \
                 last_error = $2, refresh_claimed_at = NULL, refresh_next_attempt_at = NULL, \
                 updated_at = now() WHERE id = $1 AND org_id = $3",
            )
            .bind(item.id)
            .bind("OAuth app credentials are no longer configured for this provider")
            .bind(item.org)
            .execute(tx.conn())
            .await
            .map_err(db)?;
            tx.commit().await.map_err(db)?;
            tracing::warn!(connection_id = %item.id, provider = %item.provider, "refresh_skipped_no_app_credentials");
            return Ok(());
        };
        let refresh_token = self
            .cryptor
            .decrypt(&mut tx, &org_text, Some(&refresh_enc))
            .await
            .map_err(|e| RefreshError::Crypto(e.to_string()))?;
        tx.commit().await.map_err(db)?;

        // Phase B - the provider call, outside any transaction.
        let tokens = match oauth::refresh_access_token(
            &self.http,
            &cfg,
            refresh_token.as_deref().unwrap_or(""),
        )
        .await
        {
            Ok(tokens) => tokens,
            Err(ProviderError::Oauth(message)) => {
                // Terminal (revoked/invalid). Guarded like Phase C: a connection the user
                // disconnected or reconnected while the call was in flight is not flipped by the
                // outcome of the OLD credentials.
                let last_error: String = format!("token refresh failed: {message}")
                    .chars()
                    .take(500)
                    .collect();
                let mut tx = self
                    .db
                    .begin(Tenant::new(OrgId::new(item.org)))
                    .await
                    .map_err(db)?;
                sqlx::query(
                    "UPDATE integration_connections SET status = 'error', refresh_failure_count = 0, \
                     last_error = $2, refresh_claimed_at = NULL, refresh_next_attempt_at = NULL, \
                     updated_at = now() \
                     WHERE id = $1 AND org_id = $4 AND status = 'connected' AND refresh_token_enc = $3",
                )
                .bind(item.id)
                .bind(last_error)
                .bind(&refresh_enc)
                .bind(item.org)
                .execute(tx.conn())
                .await
                .map_err(db)?;
                tx.commit().await.map_err(db)?;
                tracing::warn!(connection_id = %item.id, provider = %item.provider, "refresh_failed_terminal");
                return Ok(());
            }
            Err(error) => {
                // Transient (timeout, 5xx, 429, breaker): retry on a later sweep.
                self.schedule_retry(item.id).await?;
                tracing::warn!(connection_id = %item.id, error = %error, "refresh_failed_transient");
                return Ok(());
            }
        };

        // Phase C - record the refreshed tokens. The provider may already have ROTATED the
        // refresh token, so a transient database failure here is retried before giving up.
        for attempt in 0..PERSIST_ATTEMPTS {
            match self.persist_tokens(item, &refresh_enc, &tokens).await {
                Ok(()) => return Ok(()),
                Err(error) if attempt == PERSIST_ATTEMPTS - 1 => {
                    tracing::error!(
                        connection_id = %item.id, provider = %item.provider,
                        "refresh_persist_failed: refreshed tokens could not be stored; a rotated refresh token is lost and the connection will need a reconnect"
                    );
                    return Err(error);
                }
                Err(_) => tokio::time::sleep(PERSIST_BACKOFF * 2u32.pow(attempt)).await,
            }
        }
        Ok(())
    }

    async fn persist_tokens(
        &self,
        item: &Due,
        refresh_enc: &[u8],
        tokens: &Value,
    ) -> Result<(), RefreshError> {
        let Value::Object(map) = tokens else {
            return Err(RefreshError::Crypto(
                "token response is not an object".into(),
            ));
        };
        let text = |key: &str| match map.get(key) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        let org_text = item.org.to_string();
        let mut tx = self
            .db
            .begin(Tenant::new(OrgId::new(item.org)))
            .await
            .map_err(db)?;
        let access_enc = self
            .cryptor
            .encrypt(&mut tx, &org_text, Some(&text("access_token")))
            .await
            .map_err(|e| RefreshError::Crypto(e.to_string()))?;
        let new_refresh = text("refresh_token");
        let new_refresh_enc = if new_refresh.is_empty() {
            None
        } else {
            self.cryptor
                .encrypt(&mut tx, &org_text, Some(&new_refresh))
                .await
                .map_err(|e| RefreshError::Crypto(e.to_string()))?
        };
        let expires_in = match map.get("expires_in") {
            Some(Value::Number(n)) => n
                .as_i64()
                .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
                .unwrap_or(0),
            // `int("abc")` raises in the legacy: the persist attempt fails (retried, then the retry backoff).
            Some(Value::String(s)) if !s.is_empty() => s.trim().parse::<i64>().map_err(|_| {
                RefreshError::Crypto("token response expires_in is not an integer".into())
            })?,
            _ => 0,
        };
        // `status = 'connected' AND refresh_token_enc = $rt`: the row must still be the connection
        // this refresh started from. Phase B ran outside any transaction.
        let result = sqlx::query(
            "UPDATE integration_connections SET \
                access_token_enc = $1, \
                refresh_token_enc = COALESCE($2, refresh_token_enc), \
                token_expires_at = CASE WHEN $3 > 0 \
                    THEN now() + make_interval(secs => $3::double precision) ELSE token_expires_at END, \
                status = 'connected', last_error = NULL, refresh_failure_count = 0, \
                refresh_next_attempt_at = NULL, refresh_claimed_at = NULL, updated_at = now() \
             WHERE id = $4 AND org_id = $6 AND status = 'connected' AND refresh_token_enc = $5",
        )
        .bind(access_enc)
        .bind(new_refresh_enc)
        .bind(expires_in)
        .bind(item.id)
        .bind(refresh_enc)
        .bind(item.org)
        .execute(tx.conn())
        .await
        .map_err(db)?;
        tx.commit().await.map_err(db)?;
        if result.rows_affected() == 0 {
            tracing::info!(connection_id = %item.id, provider = %item.provider, "refresh_result_discarded_connection_changed");
        }
        Ok(())
    }
}
