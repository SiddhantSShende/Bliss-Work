//! [`DekStore`] over the real `org_keys` table, through `bliss-db` transactions.
//!
//! Every statement is the one the Python `Cryptor` issues, including the advisory-lock key
//! (`pg_advisory_xact_lock(hashtext('org_dek_rotate:' || org))`): a Python replica and a
//! Rust replica of the same service therefore serialise first-key creation and rotation on
//! the SAME lock. (messaging-svc's Go code uses `hashtextextended`, a different key; it has
//! its own database, so the two never meet.)
//!
//! `org_keys` is under FORCE row-level security: the transaction must be scoped to the
//! org (or a system scope) by `bliss-db`, which is why the context type is its [`Tx`].

use bliss_db::{DbError, Tx};
use sqlx::Row;

use crate::error::StoreError;
use crate::store::{DekStore, SettleHook, TxId};

#[derive(Debug, Default, Clone, Copy)]
pub struct PgDekStore;

fn err(e: sqlx::Error) -> StoreError {
    // bliss-db's mapping: SQLSTATE only, never a statement or a value.
    StoreError(DbError::from(e).to_string())
}

impl DekStore for PgDekStore {
    type Ctx = Tx;

    async fn current(&self, tx: &mut Tx, org: &str) -> Result<Option<(i64, Vec<u8>)>, StoreError> {
        let row = sqlx::query("SELECT key_version, wrapped_dek FROM org_keys WHERE org_id = $1::uuid AND retired_at IS NULL ORDER BY key_version DESC LIMIT 1")
            .bind(org)
            .fetch_optional(tx.conn())
            .await
            .map_err(err)?;
        row.map(|r| {
            Ok((
                i64::from(r.try_get::<i32, _>("key_version")?),
                r.try_get::<Vec<u8>, _>("wrapped_dek")?,
            ))
        })
        .transpose()
        .map_err(err)
    }

    async fn by_version(
        &self,
        tx: &mut Tx,
        org: &str,
        version: i64,
    ) -> Result<Option<Vec<u8>>, StoreError> {
        let Ok(version) = i32::try_from(version) else {
            return Ok(None);
        };
        sqlx::query_scalar(
            "SELECT wrapped_dek FROM org_keys WHERE org_id = $1::uuid AND key_version = $2",
        )
        .bind(org)
        .bind(version)
        .fetch_optional(tx.conn())
        .await
        .map_err(err)
    }

    async fn max_version(&self, tx: &mut Tx, org: &str) -> Result<i64, StoreError> {
        let v: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(key_version), 0) FROM org_keys WHERE org_id = $1::uuid",
        )
        .bind(org)
        .fetch_one(tx.conn())
        .await
        .map_err(err)?;
        Ok(i64::from(v))
    }

    async fn lock_org(&self, tx: &mut Tx, org: &str) -> Result<(), StoreError> {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind(format!("org_dek_rotate:{org}"))
            .execute(tx.conn())
            .await
            .map(|_| ())
            .map_err(err)
    }

    async fn insert_if_absent(
        &self,
        tx: &mut Tx,
        org: &str,
        version: i64,
        wrapped: &[u8],
    ) -> Result<(), StoreError> {
        let version =
            i32::try_from(version).map_err(|_| StoreError("key version out of range".into()))?;
        sqlx::query("INSERT INTO org_keys (org_id, key_version, wrapped_dek) VALUES ($1::uuid, $2, $3) ON CONFLICT (org_id, key_version) DO NOTHING")
            .bind(org)
            .bind(version)
            .bind(wrapped)
            .execute(tx.conn())
            .await
            .map(|_| ())
            .map_err(err)
    }

    async fn insert_new(
        &self,
        tx: &mut Tx,
        org: &str,
        version: i64,
        wrapped: &[u8],
    ) -> Result<(), StoreError> {
        let version =
            i32::try_from(version).map_err(|_| StoreError("key version out of range".into()))?;
        sqlx::query(
            "INSERT INTO org_keys (org_id, key_version, wrapped_dek) VALUES ($1::uuid, $2, $3)",
        )
        .bind(org)
        .bind(version)
        .bind(wrapped)
        .execute(tx.conn())
        .await
        .map(|_| ())
        .map_err(err)
    }

    async fn retire(&self, tx: &mut Tx, org: &str, version: i64) -> Result<(), StoreError> {
        let version =
            i32::try_from(version).map_err(|_| StoreError("key version out of range".into()))?;
        sqlx::query("UPDATE org_keys SET retired_at = now() WHERE org_id = $1::uuid AND key_version = $2 AND retired_at IS NULL")
            .bind(org)
            .bind(version)
            .execute(tx.conn())
            .await
            .map(|_| ())
            .map_err(err)
    }

    fn on_settle(&self, tx: &mut Tx, hook: SettleHook) -> Option<TxId> {
        Some(tx.on_settle(hook))
    }

    fn tx_id(&self, tx: &Tx) -> Option<TxId> {
        Some(tx.id())
    }
}
