//! D-02 BOUNDARY: which database scope each kind of operation runs under.
//!
//! Owner decision D-02 (notification part) is OPEN, so this port reproduces the legacy data access exactly:
//! the notification tables have NO row-level-security policy, a recipient sees and marks their own
//! notifications from EVERY organisation, `device_tokens.token` is globally unique and registering a token
//! that belongs to another user MOVES the row to the caller, and invalid-token cleanup is by token.
//!
//! Because there is no policy today, the scope below has no effect on what rows are visible; what it
//! controls is what a FUTURE policy migration (not written here) would see:
//!
//! * [`Access::User`]: every HTTP route. A tenant transaction bound to the caller's verified org AND user
//!   (`app.org_id`, `app.user_id`). A user-keyed policy (the D-02 recommendation: key to the recipient, NOT
//!   the active org, because the tested behaviour is that a recipient can read after switching org) would
//!   be satisfied by it. The org is NOT a filter anywhere.
//! * [`Access::System`]: the Kafka consumer, org purge, the outbox publisher, the readiness probe, the
//!   retention job, and the push dispatcher's token lookup / invalid-token cleanup (all cross-org by nature).
//!
//! BLOCKED until the owner answers D-02 (questions 4-6 of the decision form): adding any RLS policy or
//! `FORCE ROW LEVEL SECURITY` (the service therefore does NOT call `require_forced_rls`), deciding whether
//! `device_tokens` registration may still reassign a token across users (if it must stay, it needs a narrow
//! authorised operation instead of running under [`Access::User`]), the organisation-deletion/retention
//! scope per table, and whether notifications become org-keyed.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::system::SystemPurpose;
use bliss_db::{Db, OrgId, Tenant, Tx, UserId};

use crate::repo::RepoError;

#[derive(Clone, Debug)]
pub enum Access<'a> {
    /// A request on behalf of a verified caller (claims are strings; auth-svc mints UUIDs).
    User {
        org_id: &'a str,
        user_id: &'a str,
    },
    System,
}

impl Access<'_> {
    pub async fn begin(&self, db: &Db) -> Result<Tx, RepoError> {
        match self {
            Access::User { org_id, user_id } => {
                let org =
                    OrgId::parse(org_id).map_err(|e| RepoError::invalid_input(e.to_string()))?;
                let user =
                    UserId::parse(user_id).map_err(|e| RepoError::invalid_input(e.to_string()))?;
                Ok(db.begin(Tenant::new(org).with_caller(user)).await?)
            }
            Access::System => Ok(db.begin_system(SystemPurpose::CrossOrgWorker).await?),
        }
    }
}
