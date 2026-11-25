//! THE D-01 BOUNDARY: every SQL statement billing-svc runs lives under this module, and every unit of
//! work starts with [`Store::begin`] and a [`Scope`].
//!
//! D-01 (billing tenant isolation: application predicates only / PostgreSQL RLS / documented risk acceptance)
//! is OPEN. Nothing here chooses. Today:
//!
//! * `Scope::Org(org)` -> `bliss_db::Db::begin(Tenant::new(org))`: sets `app.org_id` for the transaction. No
//!   billing table has a policy, so the setting is not read by the database (legacy never set it either).
//! * `Scope::System(purpose)` -> `begin_system(CrossOrgWorker)`: sets `app.bypass_rls`, equally unread.
//! * `Db::connect` refuses a superuser / BYPASSRLS role outside development (shared-crate default, as in every
//!   sibling service); legacy did not check. `require_forced_rls` is deliberately NOT called.
//! * Every statement keeps EXACTLY the predicates legacy has. The doc of each function states its D-01 class
//!   (O = org-filtered; I = by id only, reached after an org-scoped check; S = system-wide by design;
//!   G = global table) and the legacy `file:line`. The statements classed I/S are the ones an answer of
//!   "require an org predicate on by-id statements" (D-01 question 3) or "RLS" (option B) would change.
//!
//! Whatever D-01 answers, the change is confined to: (1) the `Scope` -> transaction mapping in
//! [`Store::begin`], (2) the I/S-class statements here, (3) a new migration. No handler or domain module
//! touches SQL.
//!
//! Timestamps leave PostgreSQL as text (`to_char(.. AT TIME ZONE 'UTC', ..)`, [`ts`]) and are bound back as
//! text with an explicit `::timestamptz` cast; numerics and jsonb travel as text too (the workspace builds
//! sqlx without chrono/json/decimal).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbError, OrgId, Tenant, Tx};
use uuid::Uuid;

pub mod attempts;
pub mod catalog;
pub mod donations;
pub mod ledger;
pub mod membership;
pub mod outbox;
pub mod purchases;

pub type StoreResult<T> = Result<T, DbError>;

/// Why a cross-org transaction is opened (recorded in code review; mapped to one `SystemPurpose` today).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// Razorpay webhook: the org is unknown until the order id is resolved to a stored row.
    Webhook,
    /// Reconciliation scan over every org's pending purchases / ambiguous attempts.
    Reconciliation,
    /// Renewal scan over every org's due memberships.
    RenewalScan,
    /// `/readyz` `SELECT 1`.
    Readiness,
    /// auth-svc's internal donation endpoints and AEIV snapshot application (by donation id, org unknown).
    DonationSync,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Org(OrgId),
    System(Purpose),
}

#[derive(Clone)]
pub struct Store {
    db: Db,
}

impl Store {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    pub async fn begin(&self, scope: Scope) -> StoreResult<Tx> {
        match scope {
            Scope::Org(org) => self.db.begin(Tenant::new(org)).await,
            Scope::System(_purpose) => self.db.begin_system(SystemPurpose::CrossOrgWorker).await,
        }
    }

    pub async fn close(&self) {
        self.db.close().await;
    }
}

/// An org id taken from a verified JWT claim or the internal URL. Legacy hands the raw string to the driver,
/// so a malformed value is an unhandled driver error (HTTP 500); here it is `DbError::InvalidId` (also 500).
pub fn org_scope(org_id: &str) -> StoreResult<Scope> {
    Ok(Scope::Org(OrgId::parse(org_id)?))
}

/// A uuid string bound to a `uuid` column (asyncpg accepts the same textual forms as `uuid.UUID`).
pub(crate) fn uid(text: &str) -> StoreResult<Uuid> {
    Uuid::parse_str(text).map_err(|_| DbError::InvalidId("uuid"))
}

/// SQL expression rendering a `timestamptz` column as `YYYY-MM-DDTHH24:MI:SS.US` in UTC (`NULL` stays `NULL`).
/// Parse with `timeutil::UtcTime::parse`.
pub(crate) fn ts(column: &str) -> String {
    format!("to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US')")
}

pub(crate) fn parse_ts(text: Option<String>) -> StoreResult<Option<crate::timeutil::UtcTime>> {
    match text {
        None => Ok(None),
        Some(t) => crate::timeutil::UtcTime::parse(&t)
            .map(Some)
            .ok_or(DbError::Other(None)),
    }
}

/// A held order-creation lock (`purchase_order:{id}`; donations no longer create gateway orders).
///
/// Legacy takes a SESSION-scoped `pg_try_advisory_lock(hashtext(key))` on a dedicated pooled connection and
/// releases it explicitly. `bliss_db` offers no connection outside a [`Tx`], and a session lock taken inside
/// a transaction would stay on the pooled connection after commit (a leak). The equivalent here is the
/// TRANSACTION-scoped `pg_try_advisory_xact_lock(hashtext(key))` on a transaction kept open for the whole
/// order-creation window: same key space (session and transaction locks conflict with each other, so it
/// interlocks with a still-running Python replica), same non-blocking "someone else is creating this order"
/// answer, same single connection held, no row locked; it is released by dropping this value (rollback),
/// which also happens if the task is cancelled or the connection dies. No explicit unlock call can fail.
pub struct OrderLock {
    tx: Tx,
}

impl OrderLock {
    /// `None` when another request already holds the lock.
    pub async fn try_acquire(store: &Store, scope: Scope, key: &str) -> StoreResult<Option<Self>> {
        let mut tx = store.begin(scope).await?;
        let acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtext($1))")
            .bind(key)
            .fetch_one(tx.conn())
            .await?;
        if acquired {
            Ok(Some(Self { tx }))
        } else {
            // Nothing was written; end the transaction.
            let _ = tx.rollback().await;
            Ok(None)
        }
    }

    /// Release (rollback of the empty transaction). Never fails the caller's real result.
    pub async fn release(self) {
        if let Err(error) = self.tx.rollback().await {
            crate::log_event!(warn, "order_lock_release_failed", error = error.to_string());
        }
    }
}

/// `SELECT 1` for readiness (legacy: `engine.connect()` + `SELECT 1`).
pub async fn ping(store: &Store) -> StoreResult<()> {
    let mut tx = store.begin(Scope::System(Purpose::Readiness)).await?;
    sqlx::query("SELECT 1").execute(tx.conn()).await?;
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_renders_a_utc_text_column() {
        assert!(ts("created_at").contains("AT TIME ZONE 'UTC'"));
    }

    #[test]
    fn malformed_ids_are_rejected_before_any_statement() {
        assert!(uid("not-a-uuid").is_err());
        assert!(uid("0190d7a2-0000-7000-8000-000000000001").is_ok());
        assert!(org_scope("x").is_err());
    }
}
