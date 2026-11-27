//! Database conventions shared by every auth-svc module.
//!
//! ## Scopes (legacy `service.set_org_guc` / `service.set_bypass_rls`)
//!
//! * [`begin_org`]: a transaction bound to one organization (`app.org_id`), the legacy
//!   `engine.begin()` + `set_org_guc`.
//! * [`begin_bypass`]: `app.bypass_rls = 'on'` for the pre-org-context flows (login, refresh, token
//!   lookups by hash, identity resolution) - `bliss_db::system::SystemPurpose::AuthPreContext`.
//! * [`begin_worker`]: the same GUC for the cross-org background jobs (`CrossOrgWorker`).
//! * [`rescope_to_org`] / [`bypass_off`]: the legacy create-org flow starts under bypass for the slug
//!   probe, then turns bypass off and binds the new org INSIDE the same transaction. `bliss_db::Tx`
//!   fixes the scope at `begin`, so this module issues the same two transaction-local `set_config`
//!   statements the legacy code issues (see docs/migration/rust/auth-svc-migration.md (section "Merged record: auth-svc requests to the lead"): a `Tx::rescope` in `bliss-db` would be the
//!   typed home for it).
//!
//! ## Timestamps
//!
//! The workspace has no date-time crate (owner decision D-C1), so timestamps are formatted by
//! PostgreSQL in the SELECT list and compared/created in SQL:
//!
//! * [`iso_z`]: `app.dates.iso_z` (`2026-11-23T10:00:00.123Z`, milliseconds TRUNCATED).
//! * [`isoformat`]: Python `datetime.isoformat()` of a UTC-aware datetime
//!   (`2026-11-23T10:00:00.123456+00:00`; microseconds only when non-zero).
//! * [`iso_micro_z`]: pydantic's JSON rendering of a UTC `datetime` field (`...T10:00:00.123456Z`).
//!
//! ## UUIDs
//!
//! Ids are UUIDv7 (`uuid6.uuid7()` in legacy). A malformed id arriving as a raw `str` path/body
//! parameter is a driver DataError in legacy -> 400 `invalid request`; [`parse_uuid`] reproduces it.
//! Routes that declare `uuid.UUID` get FastAPI's 422 instead and must validate before this point.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::system::SystemPurpose;
use bliss_db::{Db, OrgId, Tenant, Tx};
use uuid::Uuid;

use crate::error::{ApiErr, ApiResult};

/// A fresh UUIDv7 (`service.new_uuid`).
pub fn new_uuid() -> Uuid {
    Uuid::now_v7()
}

/// `str(uuid)` form used in JSON bodies.
pub fn s(id: Uuid) -> String {
    id.hyphenated().to_string()
}

/// A raw string id handed straight to a `uuid` column in legacy: malformed -> 400 `invalid request`.
pub fn parse_uuid(raw: &str) -> ApiResult<Uuid> {
    Uuid::parse_str(raw).map_err(|_| ApiErr::new(400, "invalid request"))
}

pub async fn begin_org(db: &Db, org_id: Uuid) -> ApiResult<Tx> {
    Ok(db.begin(Tenant::new(OrgId::new(org_id))).await?)
}

pub async fn begin_org_str(db: &Db, org_id: &str) -> ApiResult<Tx> {
    // A claim that is not a UUID would be a runtime error in PostgreSQL in legacy (500);
    // other Rust services answer 401 `missing claims`. Here it is the generic 500 as in legacy.
    let org = Uuid::parse_str(org_id).map_err(|e| ApiErr::internal_logged("org id claim", e))?;
    begin_org(db, org).await
}

pub async fn begin_bypass(db: &Db) -> ApiResult<Tx> {
    Ok(db.begin_system(SystemPurpose::AuthPreContext).await?)
}

pub async fn begin_worker(db: &Db) -> ApiResult<Tx> {
    Ok(db.begin_system(SystemPurpose::CrossOrgWorker).await?)
}

/// `set_config('app.bypass_rls', 'off', true)`.
pub async fn bypass_off(tx: &mut Tx) -> ApiResult<()> {
    sqlx::query("SELECT set_config('app.bypass_rls', 'off', true)")
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// `set_config('app.org_id', <org>, true)` (`service.set_org_guc`).
pub async fn set_org_guc(tx: &mut Tx, org_id: Uuid) -> ApiResult<()> {
    sqlx::query("SELECT set_config('app.org_id', $1, true)")
        .bind(s(org_id))
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Leave the bypass scope for one organization inside the same transaction.
pub async fn rescope_to_org(tx: &mut Tx, org_id: Uuid) -> ApiResult<()> {
    bypass_off(tx).await?;
    set_org_guc(tx, org_id).await
}

/// Run `f` with bypass temporarily ON, restoring the previous value afterwards
/// (`service.presence_memberships`' discipline: restore, never write `'off'`).
pub async fn with_bypass_restored<T>(
    tx: &mut Tx,
    f: impl AsyncFnOnce(&mut Tx) -> ApiResult<T>,
) -> ApiResult<T> {
    let previous: Option<String> =
        sqlx::query_scalar("SELECT current_setting('app.bypass_rls', true)")
            .fetch_one(tx.conn())
            .await?;
    sqlx::query("SELECT set_config('app.bypass_rls', 'on', true)")
        .execute(tx.conn())
        .await?;
    let result = f(tx).await;
    sqlx::query("SELECT set_config('app.bypass_rls', $1, true)")
        .bind(previous.unwrap_or_default())
        .execute(tx.conn())
        .await?;
    result
}

/// `conn.begin_nested()`: a SAVEPOINT. Names are fixed literals chosen by the caller.
pub async fn savepoint(tx: &mut Tx, name: &'static str) -> ApiResult<()> {
    sqlx::query(&format!("SAVEPOINT {name}"))
        .execute(tx.conn())
        .await?;
    Ok(())
}

pub async fn release_savepoint(tx: &mut Tx, name: &'static str) -> ApiResult<()> {
    sqlx::query(&format!("RELEASE SAVEPOINT {name}"))
        .execute(tx.conn())
        .await?;
    Ok(())
}

pub async fn rollback_to_savepoint(tx: &mut Tx, name: &'static str) -> ApiResult<()> {
    sqlx::query(&format!("ROLLBACK TO SAVEPOINT {name}"))
        .execute(tx.conn())
        .await?;
    sqlx::query(&format!("RELEASE SAVEPOINT {name}"))
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Name of the unique constraint a failed statement violated, if it was a unique violation
/// (`service.unique_violation_constraint`).
pub fn unique_violation_constraint(error: &sqlx::Error) -> Option<String> {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            db.constraint().map(str::to_owned)
        }
        _ => None,
    }
}

pub fn is_unique_violation(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(db) if db.code().as_deref() == Some("23505"))
}

/// `iso_z(col)`: `YYYY-MM-DDTHH:MM:SS.mmmZ` (milliseconds truncated). NULL stays NULL.
pub fn iso_z(col: &str) -> String {
    format!("to_char(({col}) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS') || 'Z'")
}

/// Python `isoformat()` of a UTC-aware datetime: fraction (6 digits) only when non-zero, `+00:00`.
pub fn isoformat(col: &str) -> String {
    format!(
        "to_char(({col}) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS') || \
         CASE WHEN ({col}) = date_trunc('second', ({col})) THEN '' \
              ELSE '.' || to_char(({col}) AT TIME ZONE 'UTC', 'US') END || '+00:00'"
    )
}

/// pydantic v2 JSON rendering of a UTC datetime field: like [`isoformat`] but `Z` instead of `+00:00`.
pub fn iso_micro_z(col: &str) -> String {
    format!(
        "to_char(({col}) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS') || \
         CASE WHEN ({col}) = date_trunc('second', ({col})) THEN '' \
              ELSE '.' || to_char(({col}) AT TIME ZONE 'UTC', 'US') END || 'Z'"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_uuid_maps_garbage_to_400() {
        let error = parse_uuid("not-a-uuid").unwrap_err();
        assert_eq!(error.status, 400);
        assert_eq!(error.message, "invalid request");
        assert!(parse_uuid("018f3b1e-7c3a-7b3e-8a11-0123456789ab").is_ok());
    }

    #[test]
    fn timestamp_fragments_mention_the_column_and_zone() {
        assert!(iso_z("x.at").contains("AT TIME ZONE 'UTC'"));
        assert!(isoformat("x.at").ends_with("'+00:00'"));
        assert!(iso_micro_z("x.at").ends_with("'Z'"));
    }
}
