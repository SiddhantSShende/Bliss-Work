//! A session-level advisory lock on a dedicated pooled connection.
//!
//! Used to serialise a worker's whole drain cycle across replicas (per-key publish order, B-AUTH-16) WITHOUT holding a
//! database transaction open across a network publish: no transaction is open, no row is locked, and the connection runs
//! only the lock statements. It shares the key space (`hashtext(key)`) with `pg_try_advisory_xact_lock`, so it interlocks
//! with replicas still using the transaction-scoped form.
//!
//! Safety: the lock belongs to the connection. [`SessionLock::release`] unlocks explicitly; if that fails, or the guard is
//! dropped without releasing (task cancelled, panic), the connection is closed instead of being returned to the pool
//! still holding the lock. A crashed process or dropped TCP connection releases the lock on the server.

use sqlx::pool::PoolConnection;
use sqlx::Postgres;

use crate::error::DbError;
use crate::pool::Db;

pub struct SessionLock {
    conn: Option<PoolConnection<Postgres>>,
    key: String,
}

impl Db {
    /// Try to take the session lock for `key`. `Ok(None)` when another session holds it (nothing is held by this caller).
    pub async fn try_session_advisory_lock(&self, key: &str) -> Result<Option<SessionLock>, DbError> {
        let mut conn = self.pool.acquire().await?;
        let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtext($1)::bigint)")
            .bind(key)
            .fetch_one(&mut *conn)
            .await?;
        if !got {
            return Ok(None); // the connection goes back to the pool holding nothing
        }
        Ok(Some(SessionLock {
            conn: Some(conn),
            key: key.to_owned(),
        }))
    }
}

impl SessionLock {
    /// Unlock and return the connection to the pool. Never fails the caller's real result.
    pub async fn release(mut self) {
        let Some(mut conn) = self.conn.take() else { return };
        let unlocked = sqlx::query_scalar::<_, bool>("SELECT pg_advisory_unlock(hashtext($1)::bigint)")
            .bind(&self.key)
            .fetch_one(&mut *conn)
            .await
            .unwrap_or(false);
        if !unlocked {
            tracing::warn!("session advisory unlock failed; closing the connection so the lock cannot leak");
            conn.close_on_drop();
        }
    }
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.as_mut() {
            conn.close_on_drop();
        }
    }
}
