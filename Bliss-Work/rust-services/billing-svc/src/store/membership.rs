//! `org_membership_billing`, `membership_renewal_runs`, `org_billing_state` (ports the SQL of
//! `app/renewal.py` and `app/membership_commitment.py`). D-01 classes: O = filtered by `(org_id[, user_id])`;
//! S = the renewal scan across every org (`renewal.py:135`), the one statement without an org predicate.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use sqlx::Row;

use super::{StoreResult, parse_ts, ts, uid};
use crate::timeutil::UtcTime;

/// S. `renewal.py:_due_memberships`.
pub async fn due_memberships(tx: &mut Tx, now: UtcTime) -> StoreResult<Vec<(String, String)>> {
    let rows = sqlx::query(
        "SELECT org_id::text, user_id::text FROM org_membership_billing \
         WHERE status = 'active' AND next_renewal_at IS NOT NULL AND next_renewal_at <= $1::timestamptz \
         AND cycle_status IN ('trial', 'active', 'grace', 'suspended') ORDER BY org_id, user_id",
    )
    .bind(now.isoformat())
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|r| -> StoreResult<(String, String)> { Ok((r.try_get(0)?, r.try_get(1)?)) })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenewalRow {
    pub anchor_day: Option<i16>,
    pub next_renewal_at: Option<UtcTime>,
    pub cycle_status: String,
    pub grace_deadline: Option<UtcTime>,
    pub monthly_credits: i64,
    pub pending_monthly_credits: Option<i64>,
    pub status: String,
}

/// O. `renewal.py:213`: the membership row `FOR UPDATE`.
pub async fn lock_membership(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
) -> StoreResult<Option<RenewalRow>> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    let row = sqlx::query(&format!(
        "SELECT anchor_day, {}, cycle_status, {}, monthly_credits, pending_monthly_credits, status \
         FROM org_membership_billing WHERE org_id = $1 AND user_id = $2 FOR UPDATE",
        ts("next_renewal_at"),
        ts("grace_deadline")
    ))
    .bind(org)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    match row {
        None => Ok(None),
        Some(r) => Ok(Some(RenewalRow {
            anchor_day: r.try_get(0)?,
            next_renewal_at: parse_ts(r.try_get(1)?)?,
            cycle_status: r.try_get(2)?,
            grace_deadline: parse_ts(r.try_get(3)?)?,
            monthly_credits: r.try_get(4)?,
            pending_monthly_credits: r.try_get(5)?,
            status: r.try_get(6)?,
        })),
    }
}

/// O. `renewal.py:246`: `(status, credits_due)` of the run row for this period.
pub async fn renewal_run(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    period_start: UtcTime,
) -> StoreResult<Option<(String, i64)>> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    let row = sqlx::query(
        "SELECT status, credits_due FROM membership_renewal_runs \
         WHERE org_id = $1 AND user_id = $2 AND period_start = $3::timestamptz",
    )
    .bind(org)
    .bind(user)
    .bind(period_start.isoformat())
    .fetch_optional(tx.conn())
    .await?;
    match row {
        None => Ok(None),
        Some(r) => Ok(Some((r.try_get(0)?, r.try_get(1)?))),
    }
}

/// O. `renewal.py:265` (first failed attempt; a repeat failure is the same row).
pub async fn record_insufficient_run(
    tx: &mut Tx,
    run_id: uuid::Uuid,
    org_id: &str,
    user_id: &str,
    period_start: UtcTime,
    period_end: UtcTime,
    cost: i64,
) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "INSERT INTO membership_renewal_runs (id, org_id, user_id, period_start, period_end, credits_due, status) \
         VALUES ($1, $2, $3, $4::timestamptz, $5::timestamptz, $6, 'insufficient_funds') \
         ON CONFLICT (org_id, user_id, period_start) DO NOTHING",
    )
    .bind(run_id)
    .bind(org)
    .bind(user)
    .bind(period_start.isoformat())
    .bind(period_end.isoformat())
    .bind(cost)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `renewal.py:_mark_run_processed` (`:275`): also upgrades a row first written as `insufficient_funds`.
pub async fn mark_run_processed(
    tx: &mut Tx,
    run_id: uuid::Uuid,
    org_id: &str,
    user_id: &str,
    period_start: UtcTime,
    period_end: UtcTime,
    cost: i64,
) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "INSERT INTO membership_renewal_runs (id, org_id, user_id, period_start, period_end, credits_due, status) \
         VALUES ($1, $2, $3, $4::timestamptz, $5::timestamptz, $6, 'processed') \
         ON CONFLICT (org_id, user_id, period_start) DO UPDATE SET \
         status = 'processed', credits_due = EXCLUDED.credits_due, period_end = EXCLUDED.period_end",
    )
    .bind(run_id)
    .bind(org)
    .bind(user)
    .bind(period_start.isoformat())
    .bind(period_end.isoformat())
    .bind(cost)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `renewal.py:159`: repair a membership whose period was already `processed` but whose date was not
/// advanced, and (grace/suspended) clear the stale cycle state.
pub async fn advance_processed_and_reactivate(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    period_start: UtcTime,
    next_due: UtcTime,
) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "UPDATE org_membership_billing SET next_renewal_at = $1::timestamptz, cycle_status = 'active', \
         grace_deadline = NULL, suspended_at = NULL, updated_at = now() \
         WHERE org_id = $2 AND user_id = $3 AND next_renewal_at = $4::timestamptz",
    )
    .bind(next_due.isoformat())
    .bind(org)
    .bind(user)
    .bind(period_start.isoformat())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `renewal.py:187`.
pub async fn advance_processed(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    period_start: UtcTime,
    next_due: UtcTime,
) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "UPDATE org_membership_billing SET next_renewal_at = $1::timestamptz \
         WHERE org_id = $2 AND user_id = $3 AND next_renewal_at = $4::timestamptz",
    )
    .bind(next_due.isoformat())
    .bind(org)
    .bind(user)
    .bind(period_start.isoformat())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `renewal.py:322`: grace expired and still unfunded.
pub async fn suspend(tx: &mut Tx, org_id: &str, user_id: &str) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "UPDATE org_membership_billing SET cycle_status = 'suspended', \
         suspended_at = COALESCE(suspended_at, now()), updated_at = now() WHERE org_id = $1 AND user_id = $2",
    )
    .bind(org)
    .bind(user)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `renewal.py:341`: first unfunded miss.
pub async fn start_grace(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    deadline: UtcTime,
) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "UPDATE org_membership_billing SET cycle_status = 'grace', grace_deadline = $1::timestamptz, \
         suspended_at = NULL, updated_at = now() WHERE org_id = $2 AND user_id = $3",
    )
    .bind(deadline.isoformat())
    .bind(org)
    .bind(user)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `renewal.py:367`: successful renewal (promote pending -> current, advance, clear grace/suspension).
pub async fn renew_success(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    cost: i64,
    next_due: UtcTime,
) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "UPDATE org_membership_billing SET monthly_credits = $1, pending_monthly_credits = NULL, \
         cycle_status = 'active', grace_deadline = NULL, suspended_at = NULL, \
         next_renewal_at = $2::timestamptz, updated_at = now() WHERE org_id = $3 AND user_id = $4",
    )
    .bind(cost)
    .bind(next_due.isoformat())
    .bind(org)
    .bind(user)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `renewal.ensure_org_billing_state` (`renewal.py:115`).
pub async fn ensure_org_billing_state(
    tx: &mut Tx,
    org_id: &str,
    anchor_day: i16,
    first_due: UtcTime,
) -> StoreResult<()> {
    let org = uid(org_id)?;
    sqlx::query(
        "INSERT INTO org_billing_state (org_id, anchor_day, next_renewal_at) \
         VALUES ($1, $2, $3::timestamptz) ON CONFLICT (org_id) DO NOTHING",
    )
    .bind(org)
    .bind(anchor_day)
    .bind(first_due.isoformat())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `membership_commitment.py:87`: others' projected monthly total.
pub async fn others_projected_total(tx: &mut Tx, org_id: &str, user_id: &str) -> StoreResult<i64> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    let total: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(COALESCE(pending_monthly_credits, monthly_credits)), 0)::bigint \
         FROM org_membership_billing WHERE org_id = $1 AND status = 'active' AND user_id <> $2",
    )
    .bind(org)
    .bind(user)
    .fetch_one(tx.conn())
    .await?;
    Ok(total)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExistingMembership {
    pub status: String,
    pub anchor_day: Option<i16>,
    /// UTC day-of-month of `trial_started_at`, if set.
    pub trial_started_day: Option<i32>,
}

/// O. `membership_commitment.py:105`.
pub async fn existing_membership(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
) -> StoreResult<Option<ExistingMembership>> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    let row = sqlx::query(
        "SELECT status, anchor_day, \
         (extract(day from trial_started_at AT TIME ZONE 'UTC'))::int FROM org_membership_billing \
         WHERE org_id = $1 AND user_id = $2",
    )
    .bind(org)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    match row {
        None => Ok(None),
        Some(r) => Ok(Some(ExistingMembership {
            status: r.try_get(0)?,
            anchor_day: r.try_get(1)?,
            trial_started_day: r.try_get(2)?,
        })),
    }
}

/// O. `membership_commitment.py:117`.
pub async fn insert_membership(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    cost: i64,
) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "INSERT INTO org_membership_billing (org_id, user_id, monthly_credits, pending_monthly_credits, status) \
         VALUES ($1, $2, 0, $3, 'active')",
    )
    .bind(org)
    .bind(user)
    .bind(cost)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `membership_commitment.init_membership_trial` (`:181`): guarded by `trial_started_at IS NULL`.
pub async fn init_trial(tx: &mut Tx, org_id: &str, user_id: &str) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "UPDATE org_membership_billing SET trial_started_at = now(), trial_ends_at = now() + interval '7 days', \
         next_renewal_at = now() + interval '7 days', cycle_status = 'trial', anchor_day = extract(day from now()) \
         WHERE org_id = $1 AND user_id = $2 AND trial_started_at IS NULL",
    )
    .bind(org)
    .bind(user)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `membership_commitment.py:144`: rejoin of a `removed` row (fresh active cycle, trial kept).
pub async fn rejoin(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    cost: i64,
    next_renewal_at: UtcTime,
    anchor_day: i16,
) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "UPDATE org_membership_billing SET pending_monthly_credits = $1, status = 'active', \
         cycle_status = 'active', grace_deadline = NULL, suspended_at = NULL, \
         next_renewal_at = $2::timestamptz, anchor_day = $3, updated_at = now() \
         WHERE org_id = $4 AND user_id = $5",
    )
    .bind(cost)
    .bind(next_renewal_at.isoformat())
    .bind(anchor_day)
    .bind(org)
    .bind(user)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `membership_commitment.py:164`: role change / idempotent retry.
pub async fn update_commitment(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    cost: i64,
) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "UPDATE org_membership_billing SET pending_monthly_credits = $1, status = 'active', updated_at = now() \
         WHERE org_id = $2 AND user_id = $3",
    )
    .bind(cost)
    .bind(org)
    .bind(user)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `membership_commitment.release_membership_commitment` (`:207`). Idempotent.
pub async fn release(tx: &mut Tx, org_id: &str, user_id: &str) -> StoreResult<()> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    sqlx::query(
        "UPDATE org_membership_billing SET pending_monthly_credits = 0, status = 'removed', \
         cycle_status = 'removed', grace_deadline = NULL, suspended_at = NULL, next_renewal_at = NULL, \
         updated_at = now() WHERE org_id = $1 AND user_id = $2",
    )
    .bind(org)
    .bind(user)
    .execute(tx.conn())
    .await?;
    Ok(())
}
