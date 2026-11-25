//! A transaction that carries its tenant scope.
//!
//! The scope is applied by the constructor as the transaction's FIRST statement
//! (`set_config(..., true)`: transaction-local, so it cannot outlive the transaction
//! on a pooled connection), and the only way to reach the connection is through this
//! type. There is no way to run a query with no scope.

use std::sync::atomic::{AtomicU64, Ordering};

use sqlx::{PgConnection, Postgres, Transaction};

use crate::error::DbError;
use crate::tenant::Tenant;

/// Identity of a transaction, unique for the life of the process.
pub type TxId = u64;

/// Runs exactly once when the transaction ends: `true` = committed, `false` = rolled
/// back (explicitly, by an error, or by being dropped without a commit).
pub type SettleHook = Box<dyn FnOnce(bool) + Send + 'static>;

static NEXT_TX: AtomicU64 = AtomicU64::new(1);

/// What a transaction is allowed to see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// One organization's rows (`app.org_id`, optionally `app.user_id`).
    Tenant(Tenant),
    /// `app.bypass_rls = 'on'`: trusted server code only. See [`crate::system`].
    #[cfg(feature = "system-scope")]
    System(crate::system::SystemPurpose),
}

pub struct Tx {
    inner: Option<Transaction<'static, Postgres>>,
    scope: Scope,
    id: TxId,
    hooks: Vec<SettleHook>,
}

impl Tx {
    pub(crate) async fn begin(
        tx: Transaction<'static, Postgres>,
        scope: Scope,
    ) -> Result<Self, DbError> {
        let mut t = Self {
            inner: Some(tx),
            scope,
            id: NEXT_TX.fetch_add(1, Ordering::Relaxed),
            hooks: Vec::new(),
        };
        // FIRST statement, before the caller can run anything. If it fails, `t` is dropped,
        // which rolls the transaction back: no half-scoped transaction is ever returned.
        t.apply_scope().await?;
        Ok(t)
    }

    async fn apply_scope(&mut self) -> Result<(), DbError> {
        let scope = self.scope;
        let conn = self.conn();
        match scope {
            Scope::Tenant(t) => match t.caller {
                None => {
                    sqlx::query("SELECT set_config('app.org_id', $1, true)")
                        .bind(t.org.to_string())
                        .execute(&mut *conn)
                        .await?;
                }
                Some(user) => {
                    sqlx::query("SELECT set_config('app.org_id', $1, true), set_config('app.user_id', $2, true)")
                        .bind(t.org.to_string())
                        .bind(user.to_string())
                        .execute(&mut *conn)
                        .await?;
                }
            },
            #[cfg(feature = "system-scope")]
            Scope::System(_) => {
                sqlx::query("SELECT set_config('app.bypass_rls', 'on', true)")
                    .execute(&mut *conn)
                    .await?;
            }
        }
        Ok(())
    }

    /// The connection, for `sqlx::query(...).execute(tx.conn())`.
    pub fn conn(&mut self) -> &mut PgConnection {
        match self.inner.as_mut() {
            Some(tx) => tx,
            // `inner` is only taken by commit/rollback, which consume `self`.
            None => unreachable!("transaction already finished"),
        }
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    pub fn id(&self) -> TxId {
        self.id
    }

    /// Run `hook` when this transaction ends (see [`SettleHook`]).
    pub fn on_settle(&mut self, hook: SettleHook) -> TxId {
        self.hooks.push(hook);
        self.id
    }

    fn settle(&mut self, committed: bool) {
        for hook in std::mem::take(&mut self.hooks) {
            hook(committed);
        }
    }

    /// Commit. Hooks see `true` only if the database accepted the commit.
    pub async fn commit(mut self) -> Result<(), DbError> {
        let tx = self
            .inner
            .take()
            .unwrap_or_else(|| unreachable!("transaction already finished"));
        match tx.commit().await {
            Ok(()) => {
                self.settle(true);
                Ok(())
            }
            Err(e) => {
                self.settle(false);
                Err(e.into())
            }
        }
    }

    pub async fn rollback(mut self) -> Result<(), DbError> {
        let tx = self
            .inner
            .take()
            .unwrap_or_else(|| unreachable!("transaction already finished"));
        let r = tx.rollback().await;
        self.settle(false);
        r.map_err(Into::into)
    }
}

impl Drop for Tx {
    fn drop(&mut self) {
        // Dropped without commit/rollback: sqlx queues a rollback on the connection (it
        // runs before the connection is used again), and hooks learn it was not committed.
        if self.inner.is_some() {
            self.settle(false);
        }
    }
}

impl std::fmt::Debug for Tx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tx")
            .field("id", &self.id)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}
