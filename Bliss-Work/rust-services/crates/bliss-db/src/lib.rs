//! Postgres access with tenant isolation that fails closed.
//!
//! * [`Db::begin`] / [`Db::with_tenant`] open a transaction whose FIRST statement binds
//!   `app.org_id` with `set_config(..., true)`: transaction-local, so the setting cannot
//!   leak through a pooled connection to the next caller, and it is discarded at commit
//!   and at rollback alike.
//! * There is no way to reach the pool without a [`Tenant`] (or, behind the
//!   `system-scope` feature, a [`system::SystemPurpose`]).
//! * The database still fails closed on its own: with no context the table policies match
//!   no rows (`org_id = NULLIF(current_setting('app.org_id', true), '')::uuid` is NULL).
//! * A connecting role that bypasses RLS (superuser, `BYPASSRLS`) is refused.
//!
//! Conventions follow the Python and Go services: the GUC names `app.org_id`,
//! `app.user_id` and `app.bypass_rls`; the 10-connection / 30-minute / 30-second pool
//! and statement defaults; `schema_migrations` with the same checksum ledger.

pub mod config;
pub mod error;
pub mod lock;
pub mod migrate;
pub mod pool;
#[cfg(feature = "system-scope")]
pub mod system;
pub mod tenant;
pub mod tx;

pub use config::{DbConfig, PrivilegedRolePolicy, SecretUrl};
pub use error::DbError;
pub use pool::{ACQUIRE_BUCKETS, Db, describe_metrics};
pub use tenant::{OrgId, Tenant, UserId};
pub use tx::{Scope, SettleHook, Tx, TxId};
