//! The pool handle. There is deliberately no accessor for the underlying `PgPool`:
//! every query goes through a [`Tx`], which is scoped before the caller sees it.

use std::time::Instant;

use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row};
use tokio::task::JoinHandle;

use crate::config::{DbConfig, PrivilegedRolePolicy};
use crate::error::DbError;
use crate::tenant::Tenant;
use crate::tx::{Scope, Tx};

/// Bucket bounds (seconds) the pool-acquire histogram should be exported with, as in the
/// Python services' `db_pool_metrics`.
pub const ACQUIRE_BUCKETS: [f64; 17] = [
    0.0001, 0.00025, 0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5,
    5.0, 10.0, 30.0,
];

pub const TRANSACTION_DURATION: &str = "db_transaction_duration_seconds";
pub const TRANSACTIONS_TOTAL: &str = "db_transactions_total";

#[derive(Clone)]
pub struct Db {
    pub(crate) pool: PgPool, // crate-internal only: lock.rs needs a dedicated connection; there is still no public accessor
    service: &'static str,
    pool_label: &'static str,
    max_connections: u32,
}

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Db")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

/// Register help text with the installed metrics recorder (call once at startup).
pub fn describe_metrics() {
    metrics::describe_gauge!(
        "db_pool_checked_out",
        "Pooled connections currently checked out (in use) by the application."
    );
    metrics::describe_gauge!(
        "db_pool_idle",
        "Pooled connections open and sitting idle, available for immediate checkout."
    );
    metrics::describe_gauge!(
        "db_pool_max_capacity",
        "Maximum connections this pool can hand out at once."
    );
    metrics::describe_histogram!(
        "db_pool_acquire_duration_seconds",
        metrics::Unit::Seconds,
        "Time to begin a transaction: a checkout (idle, new, or waiting for capacity) plus BEGIN."
    );
    metrics::describe_counter!(
        "db_pool_acquire_timeouts_total",
        "Checkout attempts that exhausted the pool and timed out."
    );
    metrics::describe_histogram!(
        TRANSACTION_DURATION,
        metrics::Unit::Seconds,
        "Time from transaction scope initialization until commit, rollback, or drop."
    );
    metrics::describe_counter!(
        TRANSACTIONS_TOTAL,
        "Completed database transactions by outcome."
    );
}

impl Db {
    /// Connect, then refuse to continue if the role bypasses row-level security.
    pub async fn connect(cfg: &DbConfig) -> Result<Self, DbError> {
        let pool = PgPoolOptions::new()
            .max_connections(cfg.max_connections)
            .max_lifetime(cfg.max_lifetime)
            .acquire_timeout(cfg.acquire_timeout)
            .test_before_acquire(true) // pool_pre_ping
            .connect_with(cfg.connect_options()?)
            .await?;
        let db = Self {
            pool,
            service: cfg.service,
            pool_label: cfg.pool,
            max_connections: cfg.max_connections,
        };
        db.check_role(cfg.privileged_role).await?;
        metrics::gauge!("db_pool_max_capacity", "service" => cfg.service, "pool" => cfg.pool)
            .set(f64::from(cfg.max_connections));
        Ok(db)
    }

    async fn check_role(&self, policy: PrivilegedRolePolicy) -> Result<(), DbError> {
        let row = sqlx::query("SELECT r.rolsuper OR r.rolbypassrls AS bypasses FROM pg_roles r WHERE r.rolname = current_user").fetch_one(&self.pool).await?;
        if row.try_get::<bool, _>("bypasses")? {
            match policy {
                PrivilegedRolePolicy::Refuse => return Err(DbError::PrivilegedRole),
                PrivilegedRolePolicy::Warn => tracing::warn!(
                    service = self.service,
                    "database role bypasses row-level security: tenant isolation is NOT enforced"
                ),
            }
        }
        Ok(())
    }

    /// Fail unless every named table has RLS both ENABLED and FORCED (the table owner is
    /// otherwise exempt). Call at startup with the service's org-bearing tables.
    pub async fn require_forced_rls(&self, tables: &[&str]) -> Result<(), DbError> {
        for t in tables {
            let row = sqlx::query("SELECT c.relrowsecurity, c.relforcerowsecurity FROM pg_class c WHERE c.oid = to_regclass($1)").bind(*t).fetch_optional(&self.pool).await?;
            let enforced = match row {
                Some(r) => r.try_get::<bool, _>(0)? && r.try_get::<bool, _>(1)?,
                None => false,
            };
            if !enforced {
                return Err(DbError::RlsNotEnforced((*t).to_owned()));
            }
        }
        Ok(())
    }

    /// Begin a transaction scoped to one tenant. The org context is the first statement.
    pub async fn begin(&self, tenant: impl Into<Tenant>) -> Result<Tx, DbError> {
        self.begin_scope(Scope::Tenant(tenant.into())).await
    }

    pub(crate) async fn begin_scope(&self, scope: Scope) -> Result<Tx, DbError> {
        let start = Instant::now();
        let tx = match self.pool.begin().await {
            Ok(tx) => tx,
            Err(e) => {
                if matches!(e, sqlx::Error::PoolTimedOut) {
                    metrics::counter!("db_pool_acquire_timeouts_total", "service" => self.service, "pool" => self.pool_label).increment(1);
                }
                return Err(e.into());
            }
        };
        metrics::histogram!("db_pool_acquire_duration_seconds", "service" => self.service, "pool" => self.pool_label).record(start.elapsed().as_secs_f64());
        let mut tx = Tx::begin(tx, scope).await?;
        let started = Instant::now();
        let service = self.service;
        let pool = self.pool_label;
        tx.on_settle(Box::new(move |committed| {
            metrics::histogram!(TRANSACTION_DURATION, "service" => service, "pool" => pool)
                .record(started.elapsed().as_secs_f64());
            metrics::counter!(
                TRANSACTIONS_TOTAL,
                "service" => service,
                "pool" => pool,
                "outcome" => if committed { "commit" } else { "rollback" }
            )
            .increment(1);
        }));
        Ok(tx)
    }

    /// Run `f` in a tenant transaction: commit if it returns `Ok`, roll back if it
    /// returns `Err` (or panics, or is cancelled).
    pub async fn with_tenant<T, E>(
        &self,
        tenant: impl Into<Tenant>,
        f: impl AsyncFnOnce(&mut Tx) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<DbError>,
    {
        let mut tx = self.begin(tenant).await?;
        match f(&mut tx).await {
            Ok(v) => {
                tx.commit().await?;
                Ok(v)
            }
            Err(e) => {
                // The original error wins; a failed rollback of an already-failed transaction adds nothing.
                let _ = tx.rollback().await;
                Err(e)
            }
        }
    }

    /// Publish `db_pool_checked_out` / `db_pool_idle` every `every`. Abort the handle to stop.
    pub fn spawn_pool_gauges(&self, every: std::time::Duration) -> JoinHandle<()> {
        let (pool, service, label, max) = (
            self.pool.clone(),
            self.service,
            self.pool_label,
            self.max_connections,
        );
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            loop {
                tick.tick().await;
                let (size, idle) = (
                    pool.size(),
                    u32::try_from(pool.num_idle()).unwrap_or(u32::MAX),
                );
                metrics::gauge!("db_pool_checked_out", "service" => service, "pool" => label)
                    .set(f64::from(size.saturating_sub(idle)));
                metrics::gauge!("db_pool_idle", "service" => service, "pool" => label)
                    .set(f64::from(idle));
                metrics::gauge!("db_pool_max_capacity", "service" => service, "pool" => label)
                    .set(f64::from(max));
            }
        })
    }

    /// Close the pool, waiting for checked-out connections to be returned.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// TEST ONLY (feature `pg-tests`, never enabled in a service): the raw pool, so a test can
    /// observe a pooled connection that a scoped transaction has just released.
    #[cfg(feature = "pg-tests")]
    pub fn raw_pool_for_tests(&self) -> &PgPool {
        &self.pool
    }

    pub(crate) fn pool_for_migrations(&self) -> &PgPool {
        &self.pool
    }
}
