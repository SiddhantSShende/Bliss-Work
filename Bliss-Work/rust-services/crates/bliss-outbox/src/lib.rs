//! SQLx primitives for preserving BlissWork's transactional-outbox behaviour.
//!
//! Tenant policy is deliberately outside this crate. A caller must begin a
//! tenant or system-scoped database transaction before claiming rows.

use std::time::Duration;

use sqlx::{PgConnection, PgPool, Postgres, Transaction};

pub const DEFAULT_BATCH_SIZE: i64 = 100;
pub const DEFAULT_MAX_PUBLISH_BYTES: usize = 900_000;
pub const DEFAULT_MAX_PUBLISH_ATTEMPTS: i32 = 600;
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(500);
pub const DEFAULT_BACKOFF_CAP: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxRow {
    pub id: String,
    pub topic: String,
    pub kafka_key: Option<String>,
    pub payload: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrainStats {
    pub published: usize,
    pub quarantined: usize,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum OutboxError {
    #[error("database: {0}")]
    Database(String),
    #[error("invalid row: {0}")]
    InvalidRow(String),
}

#[derive(Clone, Debug)]
pub struct OutboxConfig {
    pub drain_lock_key: String,
    pub notify_channel: Option<String>,
    pub batch_size: i64,
    pub max_payload_bytes: usize,
    pub poll_interval: Duration,
    pub backoff_cap: Duration,
}

impl OutboxConfig {
    pub fn new(drain_lock_key: impl Into<String>) -> Self {
        Self {
            drain_lock_key: drain_lock_key.into(),
            notify_channel: None,
            batch_size: DEFAULT_BATCH_SIZE,
            max_payload_bytes: DEFAULT_MAX_PUBLISH_BYTES,
            poll_interval: DEFAULT_POLL_INTERVAL,
            backoff_cap: DEFAULT_BACKOFF_CAP,
        }
    }
}

pub struct Outbox {
    pool: PgPool,
    config: OutboxConfig,
}

/// Outbox operations on a caller-owned transaction connection.
///
/// Unlike [`Outbox`], this type does not own or acquire a pool connection. It
/// lets services keep transaction ownership inside `bliss-db::Tx`, including
/// its tenant/system scope, and makes commit/rollback decisions explicit at the
/// call site.
#[derive(Clone, Copy, Debug, Default)]
pub struct OutboxTx;

impl OutboxTx {
    pub const LEASE_SECONDS: i64 = 30;

    /// Unpublished, non-dead-lettered rows (the predicate `claim_with_lease_tx` claims on), saturating at
    /// `cap`. `LIMIT` inside the subquery stops the scan after `cap` rows, so the cost is bounded by the cap and
    /// not the table size. Rows leased by an in-flight publish are still unpublished and are counted.
    pub async fn pending_count(conn: &mut PgConnection, cap: i64) -> Result<i64, OutboxError> {
        sqlx::query_scalar(
            "SELECT count(*) FROM (SELECT 1 FROM outbox \
             WHERE published_at IS NULL AND dead_lettered_at IS NULL LIMIT $1) AS pending",
        )
        .bind(cap)
        .fetch_one(&mut *conn)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))
    }
    /// Insert an event in the caller's transaction.
    pub async fn insert(
        conn: &mut PgConnection,
        id: uuid::Uuid,
        topic: &str,
        key: Option<&str>,
        payload: &serde_json::Value,
    ) -> Result<(), OutboxError> {
        sqlx::query("INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, $2, $3, $4)")
            .bind(id)
            .bind(topic)
            .bind(key)
            .bind(payload)
            .execute(&mut *conn)
            .await
            .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(())
    }

    pub async fn try_advisory_lock(
        conn: &mut PgConnection,
        key: &str,
    ) -> Result<bool, OutboxError> {
        sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtext($1)::bigint)")
            .bind(key)
            .fetch_one(&mut *conn)
            .await
            .map_err(|error| OutboxError::Database(error.to_string()))
    }

    pub async fn claim(conn: &mut PgConnection, limit: i64) -> Result<Vec<OutboxRow>, OutboxError> {
        let rows = sqlx::query_as::<_, (uuid::Uuid, String, Option<String>, serde_json::Value)>(
            "SELECT id, topic, kafka_key, payload \
             FROM outbox \
             WHERE published_at IS NULL AND dead_lettered_at IS NULL \
             ORDER BY created_at, id \
             LIMIT $1 \
             FOR UPDATE SKIP LOCKED",
        )
        .bind(limit)
        .fetch_all(&mut *conn)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(rows
            .into_iter()
            .map(|(id, topic, kafka_key, payload)| OutboxRow {
                id: id.to_string(),
                topic,
                kafka_key,
                payload: payload.to_string(),
            })
            .collect())
    }

    pub async fn claim_with_lease_tx(
        conn: &mut PgConnection,
        limit: i64,
        owner: &str,
    ) -> Result<Vec<OutboxRow>, OutboxError> {
        let rows = sqlx::query_as::<_, (uuid::Uuid, String, Option<String>, serde_json::Value)>(
            "WITH live AS MATERIALIZED (SELECT DISTINCT kafka_key FROM outbox WHERE lease_until > now() \
                 AND published_at IS NULL AND dead_lettered_at IS NULL) \
             SELECT id, topic, kafka_key, payload FROM outbox \
             WHERE published_at IS NULL AND dead_lettered_at IS NULL \
               AND (lease_until IS NULL OR lease_until <= now()) \
               AND NOT EXISTS (SELECT 1 FROM live WHERE live.kafka_key = outbox.kafka_key) \
             ORDER BY created_at, id LIMIT $1 FOR UPDATE SKIP LOCKED",
        )
        .bind(limit)
        .fetch_all(&mut *conn)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        if !rows.is_empty() {
            let ids: Vec<uuid::Uuid> = rows.iter().map(|row| row.0).collect();
            sqlx::query(
                "UPDATE outbox SET lease_owner = $2, lease_until = now() + ($3 || ' seconds')::interval \
                 WHERE id = ANY($1) AND published_at IS NULL AND dead_lettered_at IS NULL",
            )
            .bind(&ids)
            .bind(owner)
            .bind(Self::LEASE_SECONDS)
            .execute(&mut *conn)
            .await
            .map_err(|error| OutboxError::Database(error.to_string()))?;
        }
        Ok(rows
            .into_iter()
            .map(|(id, topic, kafka_key, payload)| OutboxRow {
                id: id.to_string(),
                topic,
                kafka_key,
                payload: payload.to_string(),
            })
            .collect())
    }

    pub async fn mark_published_with_lease_tx(
        conn: &mut PgConnection,
        ids: &[uuid::Uuid],
        owner: &str,
    ) -> Result<u64, OutboxError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let result = sqlx::query(
            "UPDATE outbox SET published_at = now(), lease_owner = NULL, lease_until = NULL \
             WHERE id = ANY($1) AND lease_owner = $2 AND published_at IS NULL AND dead_lettered_at IS NULL",
        ).bind(ids).bind(owner).execute(&mut *conn).await
            .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(result.rows_affected())
    }

    /// Extend by `LEASE_SECONDS` the lease of every still-unpublished row held by `owner` (a publish may outlast one lease).
    /// Owner-fenced: rows released or reclaimed by another owner are untouched, so a stale worker cannot keep a lease it lost.
    /// Returns how many rows were renewed (0 = the claim is gone).
    pub async fn renew_lease_with_lease_tx(
        conn: &mut PgConnection,
        owner: &str,
    ) -> Result<u64, OutboxError> {
        let result = sqlx::query(
            "UPDATE outbox SET lease_until = now() + ($2 || ' seconds')::interval \
             WHERE lease_owner = $1 AND published_at IS NULL AND dead_lettered_at IS NULL",
        )
        .bind(owner)
        .bind(Self::LEASE_SECONDS)
        .execute(&mut *conn)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(result.rows_affected())
    }

    /// Release every still-unpublished row leased to `owner` WITHOUT charging an attempt (shutdown/cancellation is not a broker
    /// verdict). Fenced by the owner token, which is unique per claim. Returns how many leases were released.
    pub async fn release_claim_with_lease_tx(
        conn: &mut PgConnection,
        owner: &str,
    ) -> Result<u64, OutboxError> {
        let result = sqlx::query(
            "UPDATE outbox SET lease_owner = NULL, lease_until = NULL \
             WHERE lease_owner = $1 AND published_at IS NULL AND dead_lettered_at IS NULL",
        )
        .bind(owner)
        .execute(&mut *conn)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(result.rows_affected())
    }

    pub async fn record_publish_failure_with_lease_tx(
        conn: &mut PgConnection,
        id: uuid::Uuid,
        owner: &str,
        error: &str,
        max_attempts: i32,
    ) -> Result<bool, OutboxError> {
        let row = sqlx::query_scalar::<_, bool>(
            "UPDATE outbox SET publish_attempts = publish_attempts + 1, publish_error = left($3, 500), \
             lease_owner = NULL, lease_until = NULL, \
             dead_lettered_at = CASE WHEN publish_attempts + 1 >= $4 THEN now() ELSE dead_lettered_at END \
             WHERE id = $1 AND lease_owner = $2 AND published_at IS NULL AND dead_lettered_at IS NULL \
             RETURNING dead_lettered_at IS NOT NULL",
        ).bind(id).bind(owner).bind(error).bind(max_attempts).fetch_optional(&mut *conn).await
            .map_err(|error| OutboxError::Database(error.to_string()))?;
        // The publish loop stops at the first failure, so the rest of this claim was never attempted. Release THEIR leases
        // now (fenced by the same owner token, unique per claim; no attempt is charged). Otherwise one failing row stalls
        // every row behind it for LEASE_SECONDS per failure instead of until the next poll.
        sqlx::query(
            "UPDATE outbox SET lease_owner = NULL, lease_until = NULL \
             WHERE lease_owner = $1 AND published_at IS NULL AND dead_lettered_at IS NULL",
        )
        .bind(owner)
        .execute(&mut *conn)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(row.unwrap_or(false))
    }

    pub async fn mark_published(
        conn: &mut PgConnection,
        ids: &[uuid::Uuid],
    ) -> Result<u64, OutboxError> {
        if ids.is_empty() {
            return Ok(0);
        }
        sqlx::query(
            "UPDATE outbox SET published_at = now() \
             WHERE id = ANY($1) AND published_at IS NULL AND dead_lettered_at IS NULL",
        )
        .bind(ids)
        .execute(&mut *conn)
        .await
        .map(|result| result.rows_affected())
        .map_err(|error| OutboxError::Database(error.to_string()))
    }

    pub async fn quarantine_oversize(
        conn: &mut PgConnection,
        ids: &[uuid::Uuid],
        max_bytes: usize,
    ) -> Result<u64, OutboxError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let result = sqlx::query(
            "UPDATE outbox \
             SET dead_lettered_at = now(), \
                 publish_error = 'payload ' || octet_length(payload::text) || \
                     ' bytes exceeds the ' || $2::bigint || ' byte publish limit' \
             WHERE id = ANY($1) AND published_at IS NULL AND dead_lettered_at IS NULL",
        )
        .bind(ids)
        .bind(i64::try_from(max_bytes).unwrap_or(i64::MAX))
        .execute(&mut *conn)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(result.rows_affected())
    }

    pub async fn record_publish_failure(
        conn: &mut PgConnection,
        id: uuid::Uuid,
        error: &str,
        max_attempts: i32,
    ) -> Result<bool, OutboxError> {
        let row = sqlx::query_scalar::<_, bool>(
            "UPDATE outbox \
             SET publish_attempts = publish_attempts + 1, \
                 publish_error = left($2, 500), \
                 dead_lettered_at = CASE \
                     WHEN publish_attempts + 1 >= $3 THEN now() \
                     ELSE dead_lettered_at \
                 END \
             WHERE id = $1 AND published_at IS NULL AND dead_lettered_at IS NULL \
             RETURNING dead_lettered_at IS NOT NULL",
        )
        .bind(id)
        .bind(error)
        .bind(max_attempts)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(row.unwrap_or(false))
    }
}

impl Outbox {
    pub fn new(pool: PgPool, config: OutboxConfig) -> Self {
        Self { pool, config }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn config(&self) -> &OutboxConfig {
        &self.config
    }

    pub async fn try_advisory_lock(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<bool, OutboxError> {
        let acquired: bool =
            sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtext($1)::bigint)")
                .bind(&self.config.drain_lock_key)
                .fetch_one(&mut **tx)
                .await
                .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(acquired)
    }

    pub async fn claim(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<Vec<OutboxRow>, OutboxError> {
        let rows = sqlx::query_as::<_, (String, String, Option<String>, serde_json::Value)>(
            "SELECT id::text, topic, kafka_key, payload \
             FROM outbox \
             WHERE published_at IS NULL AND dead_lettered_at IS NULL \
             ORDER BY created_at \
             LIMIT $1 \
             FOR UPDATE SKIP LOCKED",
        )
        .bind(self.config.batch_size)
        .fetch_all(&mut **tx)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(rows
            .into_iter()
            .map(|(id, topic, kafka_key, payload)| OutboxRow {
                id,
                topic,
                kafka_key,
                payload: payload.to_string(),
            })
            .collect())
    }

    /// Claim with a fencing token. The caller commits this transaction before
    /// doing any broker I/O; an expired lease is recoverable by another worker.
    pub async fn claim_with_lease(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &str,
    ) -> Result<Vec<OutboxRow>, OutboxError> {
        let rows = sqlx::query_as::<_, (String, String, Option<String>, serde_json::Value)>(
            "WITH live AS MATERIALIZED (SELECT DISTINCT kafka_key FROM outbox WHERE lease_until > now() \
                 AND published_at IS NULL AND dead_lettered_at IS NULL) \
             SELECT id::text, topic, kafka_key, payload FROM outbox \
             WHERE published_at IS NULL AND dead_lettered_at IS NULL \
               AND (lease_until IS NULL OR lease_until <= now()) \
               AND NOT EXISTS (SELECT 1 FROM live WHERE live.kafka_key = outbox.kafka_key) \
             ORDER BY created_at, id LIMIT $1 FOR UPDATE SKIP LOCKED",
        )
        .bind(self.config.batch_size)
        .fetch_all(&mut **tx)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        if !rows.is_empty() {
            let ids: Vec<&str> = rows.iter().map(|row| row.0.as_str()).collect();
            sqlx::query(
                "UPDATE outbox SET lease_owner = $2, lease_until = now() + ($3 || ' seconds')::interval \
                 WHERE id::text = ANY($1) AND published_at IS NULL AND dead_lettered_at IS NULL",
            )
            .bind(&ids)
            .bind(owner)
            .bind(OutboxTx::LEASE_SECONDS)
            .execute(&mut **tx)
            .await
            .map_err(|error| OutboxError::Database(error.to_string()))?;
        }
        Ok(rows
            .into_iter()
            .map(|(id, topic, kafka_key, payload)| OutboxRow {
                id,
                topic,
                kafka_key,
                payload: payload.to_string(),
            })
            .collect())
    }

    pub async fn mark_published(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        ids: &[String],
    ) -> Result<u64, OutboxError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let result = sqlx::query("UPDATE outbox SET published_at = now() WHERE id::text = ANY($1)")
            .bind(ids)
            .execute(&mut **tx)
            .await
            .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(result.rows_affected())
    }

    pub async fn mark_published_with_lease(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        ids: &[String],
        owner: &str,
    ) -> Result<u64, OutboxError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let result = sqlx::query(
            "UPDATE outbox SET published_at = now(), lease_owner = NULL, lease_until = NULL \
             WHERE id::text = ANY($1) AND lease_owner = $2 AND published_at IS NULL AND dead_lettered_at IS NULL",
        )
        .bind(ids)
        .bind(owner)
        .execute(&mut **tx)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(result.rows_affected())
    }

    pub async fn quarantine_oversize(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        ids: &[String],
    ) -> Result<u64, OutboxError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let result = sqlx::query(
            "UPDATE outbox \
             SET dead_lettered_at = now(), \
                 publish_error = 'payload exceeds publish limit', \
                 publish_attempts = publish_attempts + 1 \
             WHERE id::text = ANY($1)",
        )
        .bind(ids)
        .execute(&mut **tx)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(result.rows_affected())
    }

    pub async fn record_publish_failure(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        error: &str,
    ) -> Result<bool, OutboxError> {
        let attempts: i32 = sqlx::query_scalar(
            "UPDATE outbox \
             SET publish_attempts = publish_attempts + 1, publish_error = $2 \
             WHERE id::text = $1 \
             RETURNING publish_attempts",
        )
        .bind(id)
        .bind(error)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?
        .unwrap_or(0);
        if attempts >= 8 {
            sqlx::query("UPDATE outbox SET dead_lettered_at = now() WHERE id::text = $1")
                .bind(id)
                .execute(&mut **tx)
                .await
                .map_err(|error| OutboxError::Database(error.to_string()))?;
            return Ok(true);
        }
        Ok(false)
    }

    pub async fn record_publish_failure_with_lease(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        owner: &str,
        error: &str,
        max_attempts: i32,
    ) -> Result<bool, OutboxError> {
        let row = sqlx::query_scalar::<_, bool>(
            "UPDATE outbox SET publish_attempts = publish_attempts + 1, publish_error = left($3, 500), \
             lease_owner = NULL, lease_until = NULL, \
             dead_lettered_at = CASE WHEN publish_attempts + 1 >= $4 THEN now() ELSE dead_lettered_at END \
             WHERE id::text = $1 AND lease_owner = $2 AND published_at IS NULL AND dead_lettered_at IS NULL \
             RETURNING dead_lettered_at IS NOT NULL",
        )
        .bind(id)
        .bind(owner)
        .bind(error)
        .bind(max_attempts)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| OutboxError::Database(error.to_string()))?;
        Ok(row.unwrap_or(false))
    }

    pub fn oversize_ids(&self, rows: &[OutboxRow]) -> Vec<String> {
        rows.iter()
            .filter(|row| row.payload.len() > self.config.max_payload_bytes)
            .map(|row| row.id.clone())
            .collect()
    }

    pub fn retry_delay(consecutive_failures: u32) -> Duration {
        if consecutive_failures == 0 {
            return DEFAULT_POLL_INTERVAL;
        }
        let millis = DEFAULT_POLL_INTERVAL
            .as_millis()
            .saturating_mul(1u128 << consecutive_failures.min(20));
        Duration::from_millis(millis.min(DEFAULT_BACKOFF_CAP.as_millis()) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_delay_caps_at_30_seconds() {
        assert_eq!(Outbox::retry_delay(0), Duration::from_millis(500));
        assert_eq!(Outbox::retry_delay(1), Duration::from_millis(1000));
        assert_eq!(Outbox::retry_delay(20), Duration::from_secs(30));
    }

    #[test]
    fn outbox_row_payload_limit_is_byte_based() {
        let config = OutboxConfig::new("test");
        assert_eq!(config.max_payload_bytes, DEFAULT_MAX_PUBLISH_BYTES);
    }

    #[test]
    fn outbox_config_preserves_explicit_defaults() {
        let config = OutboxConfig::new("taskboard:task:outbox-drain");
        assert_eq!(config.drain_lock_key, "taskboard:task:outbox-drain");
        assert_eq!(config.batch_size, 100);
        assert_eq!(config.poll_interval, Duration::from_millis(500));
        assert_eq!(config.backoff_cap, Duration::from_secs(30));
    }
}
