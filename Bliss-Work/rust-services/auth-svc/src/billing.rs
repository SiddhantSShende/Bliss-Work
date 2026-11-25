//! Subscription state machine and the entitlement core (`billing/state_machine.py`, `billing/entitlement.py`,
//! `billing/policy.py`). THE place member limits and access are computed.
//!
//! Instants are carried as Unix epoch seconds (`f64`, from `extract(epoch FROM col)` in SQL) because the workspace has no
//! date-time crate (D-C1); the resolver arithmetic (`end + recovery`, `end - 7 days`, ...) is plain seconds and is therefore
//! identical to the legacy `timedelta` arithmetic on UTC datetimes.
//!
//! NOT in this module (remaining, see the migration doc): AEIV client/signing/events/lifecycle/reconcile/scheduler/notify
//! and the `/auth/billing/*` and AEIV-webhook routes.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use sqlx::Row;

use crate::config::Settings;
use crate::error::{ApiErr, ApiResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    TrialActive,
    TrialExpired,
    Active,
    RenewalDue,
    PaymentPending,
    PastDue,
    Suspended,
    Cancelled,
    DeletionPending,
    Deleted,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TrialActive => "TRIAL_ACTIVE",
            Self::TrialExpired => "TRIAL_EXPIRED",
            Self::Active => "ACTIVE",
            Self::RenewalDue => "RENEWAL_DUE",
            Self::PaymentPending => "PAYMENT_PENDING",
            Self::PastDue => "PAST_DUE",
            Self::Suspended => "SUSPENDED",
            Self::Cancelled => "CANCELLED",
            Self::DeletionPending => "DELETION_PENDING",
            Self::Deleted => "DELETED",
        }
    }

    /// `ACCESS_STATES`.
    pub fn grants_access(self) -> bool {
        !matches!(
            self,
            Self::Suspended | Self::DeletionPending | Self::Deleted
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub trial_days: i64,
    pub trial_member_limit: i64,
    pub renewal_reminder_days: i64,
    pub recovery_hours: i64,
    pub deletion_days: i64,
    pub deletion_warning_hours: i64,
}

impl Policy {
    pub fn from_settings(s: &Settings) -> Self {
        Self {
            trial_days: s.billing_trial_days,
            trial_member_limit: s.billing_trial_member_limit,
            renewal_reminder_days: s.billing_renewal_reminder_days,
            recovery_hours: s.billing_recovery_hours,
            deletion_days: s.billing_deletion_days,
            deletion_warning_hours: s.billing_deletion_warning_hours,
        }
    }
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            trial_days: 7,
            trial_member_limit: 9,
            renewal_reminder_days: 7,
            recovery_hours: 48,
            deletion_days: 7,
            deletion_warning_hours: 24,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub trial_ends_at: Option<f64>,
    pub aeiv_subscription_id: Option<String>,
    pub aeiv_status: Option<String>,
    pub period_end: Option<f64>,
    pub cancel_at_period_end: bool,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Resolution {
    pub status: Status,
    pub access: bool,
    pub suspend_at: Option<f64>,
    pub delete_at: Option<f64>,
    pub ends_at: Option<f64>,
    pub next_change_at: Option<f64>,
}

const HOUR: f64 = 3600.0;
const DAY: f64 = 86_400.0;

fn anchor(f: &Facts) -> Option<f64> {
    if f.aeiv_subscription_id
        .as_deref()
        .is_some_and(|s| !s.is_empty())
        && f.period_end.is_some()
    {
        return f.period_end;
    }
    f.trial_ends_at
}

fn in_set(status: &Option<String>, set: &[&str]) -> bool {
    status.as_deref().is_some_and(|s| set.contains(&s))
}

/// `resolve(facts, now, policy)`: ONE pure resolver; status is derived from stored facts and the clock.
pub fn resolve(f: &Facts, now: f64, p: &Policy) -> Resolution {
    if f.deleted {
        return Resolution {
            status: Status::Deleted,
            access: false,
            suspend_at: None,
            delete_at: None,
            ends_at: anchor(f),
            next_change_at: None,
        };
    }
    let Some(end) = anchor(f) else {
        return Resolution {
            status: Status::TrialActive,
            access: true,
            suspend_at: None,
            delete_at: None,
            ends_at: None,
            next_change_at: None,
        };
    };
    let suspend_at = end + p.recovery_hours as f64 * HOUR;
    let delete_at = end + p.deletion_days as f64 * DAY;
    let warn_at = delete_at - p.deletion_warning_hours as f64 * HOUR;
    let paid = f
        .aeiv_subscription_id
        .as_deref()
        .is_some_and(|s| !s.is_empty())
        && f.period_end.is_some();
    let res = |status: Status, next: Option<f64>| Resolution {
        status,
        access: status.grants_access(),
        suspend_at: Some(suspend_at),
        delete_at: Some(delete_at),
        ends_at: Some(end),
        next_change_at: next,
    };
    let ended =
        f.cancel_at_period_end || in_set(&f.aeiv_status, &["cancelled", "expired", "deleted"]);
    let failing = in_set(&f.aeiv_status, &["past_due", "halted"]);
    if now < end {
        if !paid {
            return res(Status::TrialActive, Some(end));
        }
        if failing {
            return res(Status::PastDue, Some(end));
        }
        let remind = end - p.renewal_reminder_days as f64 * DAY;
        if ended {
            return res(Status::Active, Some(end));
        }
        if now >= remind {
            return res(Status::RenewalDue, Some(end));
        }
        return res(Status::Active, Some(remind));
    }
    if now < suspend_at {
        if !paid {
            return res(Status::TrialExpired, Some(suspend_at));
        }
        if ended {
            return res(Status::Cancelled, Some(suspend_at));
        }
        if failing {
            return res(Status::PastDue, Some(suspend_at));
        }
        return res(Status::PaymentPending, Some(suspend_at));
    }
    if now < warn_at {
        return res(Status::Suspended, Some(warn_at));
    }
    res(Status::DeletionPending, Some(delete_at))
}

/// The `_SELECT` of the entitlement module with epoch-second timestamps.
pub const SELECT_SUBSCRIPTION: &str = "SELECT org_id::text AS org_id, aeiv_subscription_id, aeiv_status, grants_access, member_limit, plan_type, \
    extract(epoch FROM trial_started_at)::float8 AS trial_started_at, extract(epoch FROM trial_ends_at)::float8 AS trial_ends_at, \
    extract(epoch FROM current_period_start)::float8 AS current_period_start, extract(epoch FROM current_period_end)::float8 AS current_period_end, \
    extract(epoch FROM next_billing_date)::float8 AS next_billing_date, cancel_at_period_end, \
    extract(epoch FROM suspend_at)::float8 AS suspend_at, extract(epoch FROM delete_at)::float8 AS delete_at, over_limit, \
    subscription_status, last_event_version, last_event_id, last_payment_reference \
    FROM organization_subscriptions WHERE org_id = $1::uuid";

/// `Facts` from a row of [`SELECT_SUBSCRIPTION`].
pub fn facts_from_row(row: &sqlx::postgres::PgRow) -> Result<Facts, sqlx::Error> {
    let status: Option<String> = row.try_get("subscription_status")?;
    Ok(Facts {
        trial_ends_at: row.try_get("trial_ends_at")?,
        aeiv_subscription_id: row.try_get("aeiv_subscription_id")?,
        aeiv_status: row.try_get("aeiv_status")?,
        period_end: row.try_get("current_period_end")?,
        cancel_at_period_end: row
            .try_get::<Option<bool>, _>("cancel_at_period_end")?
            .unwrap_or(false),
        deleted: status.as_deref() == Some("DELETED"),
    })
}

pub async fn db_now(tx: &mut Tx) -> ApiResult<f64> {
    Ok(
        sqlx::query_scalar::<_, f64>("SELECT extract(epoch FROM now())::float8")
            .fetch_one(tx.conn())
            .await?,
    )
}

/// `create_trial`: idempotent; called from the org-creation transaction and as self-healing.
pub async fn create_trial(tx: &mut Tx, org_id: &str, policy: &Policy) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO organization_subscriptions (org_id, plan_type, subscription_status, member_limit, trial_started_at, trial_ends_at) \
         VALUES ($1::uuid, 'trial', 'TRIAL_ACTIVE', $2, now(), now() + make_interval(days => $3::int)) ON CONFLICT (org_id) DO NOTHING",
    )
    .bind(org_id)
    .bind(policy.trial_member_limit as i32)
    .bind(policy.trial_days as i32)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// `lock_row`: SELECT ... FOR UPDATE the subscription row, creating the trial first if the org predates billing.
pub async fn lock_row(
    tx: &mut Tx,
    org_id: &str,
    policy: &Policy,
) -> ApiResult<sqlx::postgres::PgRow> {
    let sql = format!("{SELECT_SUBSCRIPTION} FOR UPDATE");
    if let Some(row) = sqlx::query(&sql)
        .bind(org_id)
        .fetch_optional(tx.conn())
        .await?
    {
        return Ok(row);
    }
    create_trial(tx, org_id, policy).await?;
    Ok(sqlx::query(&sql).bind(org_id).fetch_one(tx.conn()).await?)
}

/// `count_seats`: (active members, reserved pending invitations).
pub async fn count_seats(
    tx: &mut Tx,
    org_id: &str,
    exclude_invite_id: Option<&str>,
) -> ApiResult<(i64, i64)> {
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM users WHERE org_id = $1::uuid AND status = 'active'",
    )
    .bind(org_id)
    .fetch_one(tx.conn())
    .await?;
    let reserved: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM invites WHERE org_id = $1::uuid AND status = 'pending' AND expires_at > now() \
         AND ($2::uuid IS NULL OR id <> $2::uuid)",
    )
    .bind(org_id)
    .bind(exclude_invite_id)
    .fetch_one(tx.conn())
    .await?;
    Ok((active, reserved))
}

/// `reserve_seat`: take the org's subscription row lock and verify `count` more seats fit. 403 when suspended,
/// 402 when at or over the limit. The lock is held until the caller's transaction ends.
pub async fn reserve_seat(
    tx: &mut Tx,
    org_id: &str,
    policy: &Policy,
    count: i64,
    exclude_invite_id: Option<&str>,
) -> ApiResult<()> {
    let row = lock_row(tx, org_id, policy).await?;
    let now = db_now(tx).await?;
    let resolution = resolve(&facts_from_row(&row)?, now, policy);
    if !resolution.access {
        return Err(ApiErr::forbidden("organization subscription is suspended"));
    }
    let (active, reserved) = count_seats(tx, org_id, exclude_invite_id).await?;
    let limit: i32 = row.try_get("member_limit")?;
    let limit = i64::from(limit);
    if active > limit {
        return Err(ApiErr::new(
            402,
            "organization is over its member limit; deactivate members or add seats",
        ));
    }
    if active + reserved + count > limit {
        return Err(ApiErr::new(
            402,
            format!("member limit reached ({limit}); add seats to invite more people"),
        ));
    }
    Ok(())
}

/// `refresh_over_limit` / `release_seat`: refresh the over-limit flag under the lock.
pub async fn refresh_over_limit(tx: &mut Tx, org_id: &str, policy: &Policy) -> ApiResult<bool> {
    let row = lock_row(tx, org_id, policy).await?;
    let (active, _) = count_seats(tx, org_id, None).await?;
    let limit: i32 = row.try_get("member_limit")?;
    let current: Option<bool> = row.try_get("over_limit")?;
    let over = active > i64::from(limit);
    if Some(over) != current {
        sqlx::query("UPDATE organization_subscriptions SET over_limit = $1, updated_at = now() WHERE org_id = $2::uuid")
            .bind(over)
            .bind(org_id)
            .execute(tx.conn())
            .await?;
    }
    Ok(over)
}

/// `org_subscription_blocks`: true when the user's organization has no access AND the user is not an
/// owner/administrator (who must still sign in to renew). A missing subscription row does not block.
pub async fn org_subscription_blocks(
    tx: &mut Tx,
    user_id: &str,
    policy: &Policy,
) -> ApiResult<bool> {
    let sql = "SELECT s.aeiv_subscription_id, s.aeiv_status, s.cancel_at_period_end, s.subscription_status, \
               extract(epoch FROM s.trial_ends_at)::float8 AS trial_ends_at, \
               extract(epoch FROM s.current_period_end)::float8 AS current_period_end, \
               extract(epoch FROM now())::float8 AS now, \
               EXISTS (SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = u.id AND r.name = 'org_admin') AS is_admin \
               FROM users u JOIN organization_subscriptions s ON s.org_id = u.org_id WHERE u.id = $1::uuid";
    let Some(row) = sqlx::query(sql)
        .bind(user_id)
        .fetch_optional(tx.conn())
        .await?
    else {
        return Ok(false);
    };
    if row.try_get::<bool, _>("is_admin")? {
        return Ok(false);
    }
    let now: f64 = row.try_get("now")?;
    Ok(!resolve(&facts_from_row(&row)?, now, policy).access)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trial(end: f64) -> Facts {
        Facts {
            trial_ends_at: Some(end),
            ..Facts::default()
        }
    }

    #[test]
    fn trial_lifecycle_matches_the_state_machine() {
        let p = Policy::default();
        let end = 1_000_000.0;
        assert_eq!(
            resolve(&trial(end), end - 1.0, &p).status,
            Status::TrialActive
        );
        assert_eq!(
            resolve(&trial(end), end + 1.0, &p).status,
            Status::TrialExpired
        );
        assert!(resolve(&trial(end), end + 1.0, &p).access);
        let suspended = resolve(&trial(end), end + 48.0 * 3600.0, &p);
        assert_eq!(suspended.status, Status::Suspended);
        assert!(!suspended.access);
        assert_eq!(
            resolve(&trial(end), end + 7.0 * 86_400.0, &p).status,
            Status::DeletionPending
        );
    }

    #[test]
    fn paid_states_and_terminal_deleted() {
        let p = Policy::default();
        let paid = Facts {
            aeiv_subscription_id: Some("s".into()),
            period_end: Some(10_000_000.0),
            ..Facts::default()
        };
        assert_eq!(resolve(&paid, 1.0, &p).status, Status::Active);
        assert_eq!(
            resolve(&paid, 10_000_000.0 - 3.0 * 86_400.0, &p).status,
            Status::RenewalDue
        );
        let failing = Facts {
            aeiv_status: Some("halted".into()),
            ..paid.clone()
        };
        assert_eq!(resolve(&failing, 1.0, &p).status, Status::PastDue);
        let deleted = Facts {
            deleted: true,
            ..paid
        };
        assert_eq!(resolve(&deleted, 1.0, &p).status, Status::Deleted);
        assert_eq!(
            resolve(&Facts::default(), 5.0, &p).status,
            Status::TrialActive
        );
    }
}
