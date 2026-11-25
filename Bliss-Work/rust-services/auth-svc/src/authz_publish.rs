//! Publishes `users.authz_version` and the suspended-organization flags to Redis
//! (`app/authz_publish.py`): the other half of `bliss-authz`.
//!
//! Redis layout consumed by every verifying service (`bliss_authz`):
//!
//! * `authz:v:<userId>` = latest version (set-if-newer script, TTL 2 h);
//! * `orgsusp:<orgId>` = `1` for SUSPENDED / DELETION_PENDING / DELETED organizations (TTL 10 min, refreshed on
//!   every reconcile; explicit DEL restores at once);
//! * `authz:ready` = sentinel (`int(now)`, TTL 90 s) refreshed ONLY after a complete successful pass, so a flushed
//!   Redis never silently re-validates a revoked token;
//! * pub/sub `authz:changed` (`<userId>:<version>`) and `orgsusp:changed` (`<orgId>:1|0`) for ws-gateway.
//!
//! Three duties, all idempotent:
//! 1. [`Publisher::flush_pending`] after every successful MUTATING request, BEFORE the response leaves; on a
//!    Redis failure the response becomes 503 `AUTHZ_PROPAGATION_PENDING` with `Retry-After: 5` ([`middleware`]).
//! 2. [`Publisher::reconcile`] every 20 s: republish everyone changed in the last 15 minutes, sync the org flags,
//!    THEN refresh the sentinel.
//! 3. Announcements on the channels above.
//!
//! The scan watermark is the DB clock (`clock_timestamp()`), exactly as legacy, with a 30 s overlap.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use bliss_authz::{CHANNEL, KEY_PREFIX, ORG_CHANNEL, ORG_KEY_PREFIX, SENTINEL_KEY};
use bliss_db::Db;
use sqlx::Row;
use tokio::sync::{Mutex, watch};

use crate::dbx;
use crate::redisx::{Rx, RxError};

pub const KEY_TTL_SECONDS: u64 = 2 * 3600;
pub const ORG_FLAG_TTL_SECONDS: u64 = 10 * 60;
pub const SENTINEL_TTL_SECONDS: u64 = 90;
pub const RECONCILE_INTERVAL: Duration = Duration::from_secs(20);
pub const RECONCILE_WINDOW_SECONDS: f64 = 15.0 * 60.0;
pub const SCAN_OVERLAP_SECONDS: f64 = 30.0;
pub const SUSPENDED_STATES: [&str; 3] = ["SUSPENDED", "DELETION_PENDING", "DELETED"];
/// Mutating requests after which the suspended-organization flags are re-synced at once.
pub const BILLING_PATH_PREFIXES: [&str; 2] = ["/v1/integrations/aeiv/", "/auth/billing/"];

#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error("redis: {0}")]
    Redis(String),
    #[error("database: {0}")]
    Database(String),
}

impl From<RxError> for PublishError {
    fn from(e: RxError) -> Self {
        Self::Redis(e.0)
    }
}

impl From<sqlx::Error> for PublishError {
    fn from(e: sqlx::Error) -> Self {
        Self::Database(bliss_db::DbError::from(e).to_string())
    }
}

impl From<bliss_db::DbError> for PublishError {
    fn from(e: bliss_db::DbError) -> Self {
        Self::Database(e.to_string())
    }
}

struct Inner {
    watermark: Option<f64>,
    known_suspended: BTreeSet<String>,
}

pub struct Publisher {
    db: Db,
    redis: Option<Rx>,
    inner: Mutex<Inner>,
}

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn increment_failure(place: &'static str) {
    metrics::counter!("authz_publish_failures_total", "where" => place).increment(1);
}

impl Publisher {
    /// `build_publisher`: unset URL is a startup error in production, a disabled publisher elsewhere.
    pub fn build(db: Db, url: &str, production: bool) -> Result<Self, String> {
        if url.is_empty() {
            if production {
                return Err("AUTHZ_REDIS_URL (or REDIS_URL) must be set in production".to_owned());
            }
            return Ok(Self {
                db,
                redis: None,
                inner: Mutex::new(Inner {
                    watermark: None,
                    known_suspended: BTreeSet::new(),
                }),
            });
        }
        let redis = Rx::open(url, Duration::from_secs(1)).map_err(|e| e.0)?;
        Ok(Self {
            db,
            redis: Some(redis),
            inner: Mutex::new(Inner {
                watermark: None,
                known_suspended: BTreeSet::new(),
            }),
        })
    }

    pub fn enabled(&self) -> bool {
        self.redis.is_some()
    }

    /// Users changed since `since_epoch`, with the DB clock reading taken in the same statement.
    async fn scan(&self, since_epoch: f64) -> Result<(BTreeMap<String, i64>, f64), PublishError> {
        let mut tx = dbx::begin_bypass(&self.db)
            .await
            .map_err(|e| PublishError::Database(e.to_string()))?;
        let rows = sqlx::query(
            "SELECT id::text AS id, authz_version, extract(epoch FROM clock_timestamp())::float8 AS now \
               FROM users WHERE authz_changed_at >= to_timestamp($1::float8)",
        )
        .bind(since_epoch)
        .fetch_all(tx.conn())
        .await?;
        let now = match rows.first() {
            Some(row) => row.try_get::<f64, _>("now")?,
            None => {
                sqlx::query_scalar::<_, f64>("SELECT extract(epoch FROM clock_timestamp())::float8")
                    .fetch_one(tx.conn())
                    .await?
            }
        };
        let mut versions = BTreeMap::new();
        for row in &rows {
            versions.insert(
                row.try_get::<String, _>("id")?,
                row.try_get::<i64, _>("authz_version")?,
            );
        }
        tx.commit().await?;
        Ok((versions, now))
    }

    /// Write the versions (never lowering one) and announce them. Errors on any Redis failure.
    pub async fn publish(&self, versions: &BTreeMap<String, i64>) -> Result<(), PublishError> {
        let Some(redis) = &self.redis else {
            return Ok(());
        };
        if versions.is_empty() {
            return Ok(());
        }
        let entries: Vec<(String, i64)> = versions
            .iter()
            .map(|(u, v)| (format!("{KEY_PREFIX}{u}"), *v))
            .collect();
        redis.set_if_newer(&entries, KEY_TTL_SECONDS).await?;
        let messages: Vec<(String, String)> = versions
            .iter()
            .map(|(u, v)| (CHANNEL.to_owned(), format!("{u}:{v}")))
            .collect();
        redis.publish_many(&messages).await?;
        metrics::counter!("authz_versions_published_total").increment(versions.len() as u64);
        Ok(())
    }

    /// `sync_org_suspensions`: make Redis say exactly which organizations are suspended. Returns (flagged, cleared).
    pub async fn sync_org_suspensions(&self) -> Result<(usize, usize), PublishError> {
        let Some(redis) = &self.redis else {
            return Ok((0, 0));
        };
        let mut tx = dbx::begin_bypass(&self.db)
            .await
            .map_err(|e| PublishError::Database(e.to_string()))?;
        let rows = sqlx::query(
            "SELECT org_id::text AS org_id FROM organization_subscriptions WHERE subscription_status = ANY($1)",
        )
        .bind(SUSPENDED_STATES.iter().map(|s| (*s).to_owned()).collect::<Vec<String>>())
        .fetch_all(tx.conn())
        .await?;
        tx.commit().await?;
        let mut current: BTreeSet<String> = BTreeSet::new();
        for row in &rows {
            current.insert(row.try_get::<String, _>("org_id")?);
        }
        let flag_keys: Vec<String> = current
            .iter()
            .map(|o| format!("{ORG_KEY_PREFIX}{o}"))
            .collect();
        redis
            .set_many_ex(&flag_keys, "1", ORG_FLAG_TTL_SECONDS)
            .await?;
        let stale: Vec<String> = redis
            .scan(&format!("{ORG_KEY_PREFIX}*"), 500)
            .await?
            .into_iter()
            .filter(|k| !current.contains(&k[ORG_KEY_PREFIX.len()..]))
            .collect();
        let mut inner = self.inner.lock().await;
        let newly: Vec<&String> = current.difference(&inner.known_suspended).collect();
        let cleared: Vec<(String, String, String)> = stale
            .iter()
            .map(|k| {
                (
                    k.clone(),
                    ORG_CHANNEL.to_owned(),
                    format!("{}:0", &k[ORG_KEY_PREFIX.len()..]),
                )
            })
            .collect();
        redis.del_and_publish(&cleared).await?;
        let announced: Vec<(String, String)> = newly
            .iter()
            .map(|o| (ORG_CHANNEL.to_owned(), format!("{o}:1")))
            .collect();
        redis.publish_many(&announced).await?;
        inner.known_suspended = current.clone();
        Ok((current.len(), stale.len()))
    }

    /// Publish everything that changed since the last scan (called by the middleware).
    pub async fn flush_pending(&self) -> Result<(), PublishError> {
        if !self.enabled() {
            return Ok(());
        }
        let mut inner = self.inner.lock().await;
        let since = inner
            .watermark
            .unwrap_or_else(|| unix_now() - RECONCILE_WINDOW_SECONDS)
            - SCAN_OVERLAP_SECONDS;
        let (versions, now) = self.scan(since).await?;
        self.publish(&versions).await?;
        inner.watermark = Some(now);
        Ok(())
    }

    /// Republish the whole recent window, then (only then) refresh the sentinel.
    pub async fn reconcile(&self) -> Result<(), PublishError> {
        let Some(redis) = &self.redis else {
            return Ok(());
        };
        let mut inner_guard = self.inner.lock().await;
        let (versions, now) = self.scan(unix_now() - RECONCILE_WINDOW_SECONDS).await?;
        self.publish(&versions).await?;
        // Release the lock around the org sync: it takes the same lock for `known_suspended`.
        drop(inner_guard);
        self.sync_org_suspensions().await?;
        redis
            .set_ex(
                SENTINEL_KEY,
                &(now as i64).to_string(),
                SENTINEL_TTL_SECONDS,
            )
            .await?;
        inner_guard = self.inner.lock().await;
        inner_guard.watermark = Some(now);
        drop(inner_guard);
        metrics::gauge!("authz_publisher_last_success_timestamp_seconds").set(unix_now());
        Ok(())
    }

    /// The reconcile loop (`run`): survives Redis and DB outages.
    pub async fn run(self: Arc<Self>, mut stop: watch::Receiver<bool>) {
        while !*stop.borrow() {
            if let Err(error) = self.reconcile().await {
                increment_failure("reconcile");
                tracing::error!(error = %error, "authz_reconcile_failed");
            }
            tokio::select! {
                () = tokio::time::sleep(RECONCILE_INTERVAL) => {}
                _ = stop.changed() => {}
            }
        }
    }

    pub fn record_request_failure() {
        increment_failure("request");
    }
}

/// True for methods that never need an authorization publish.
pub fn is_safe_method(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "OPTIONS")
}

/// True when the path is one after which org suspension flags are re-synced at once.
pub fn is_billing_path(path: &str) -> bool {
    BILLING_PATH_PREFIXES.iter().any(|p| path.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn billing_path_prefixes() {
        assert!(is_billing_path("/auth/billing/handover"));
        assert!(is_billing_path("/v1/integrations/aeiv/events"));
        assert!(!is_billing_path("/auth/me"));
    }

    #[test]
    fn safe_methods() {
        assert!(is_safe_method("GET") && is_safe_method("OPTIONS") && !is_safe_method("POST"));
    }

    #[test]
    fn the_set_if_newer_script_is_the_legacy_text() {
        assert!(crate::redisx::SET_IF_NEWER.contains("tonumber(cur) < v"));
    }
}
