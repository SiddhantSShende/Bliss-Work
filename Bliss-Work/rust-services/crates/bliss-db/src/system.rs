//! The trusted, cross-org scope (`app.bypass_rls = 'on'`), behind the `system-scope`
//! feature.
//!
//! The legacy services use this in-policy switch (129 call sites) for exactly two
//! things, and so does this crate - nothing broader:
//!
//! * [`SystemPurpose::AuthPreContext`]: auth flows that look a user up by blind index or
//!   token hash BEFORE the org is known.
//! * [`SystemPurpose::CrossOrgWorker`]: Kafka consumers, the outbox poller, projection
//!   upserts and schedulers, which legitimately span orgs.
//!
//! It is NOT a role-level bypass: the connecting role is refused if it has `BYPASSRLS` or
//! is a superuser, so this scope relies only on what the table policies themselves allow.
//! It is never driven by request input (there is no constructor taking a string), every
//! use is counted by purpose (`db_system_scope_total`), and a service must enable the
//! feature in its own `Cargo.toml` to call it at all, so the dependency is visible in
//! review.

use crate::error::DbError;
use crate::pool::Db;
use crate::tx::{Scope, Tx};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemPurpose {
    AuthPreContext,
    CrossOrgWorker,
}

impl SystemPurpose {
    pub fn label(self) -> &'static str {
        match self {
            Self::AuthPreContext => "auth_pre_context",
            Self::CrossOrgWorker => "cross_org_worker",
        }
    }
}

impl Db {
    /// Begin a cross-org transaction. Trusted server code only.
    pub async fn begin_system(&self, purpose: SystemPurpose) -> Result<Tx, DbError> {
        metrics::counter!("db_system_scope_total", "purpose" => purpose.label()).increment(1);
        self.begin_scope(Scope::System(purpose)).await
    }
}
