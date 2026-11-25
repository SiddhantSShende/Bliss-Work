//! Subscription state machine and the entitlement core (`billing/state_machine.py`, `billing/entitlement.py`,
//! `billing/policy.py`). THE place member limits and access are computed.
//!
//! Instants are carried as Unix epoch seconds (`f64`, from `extract(epoch FROM col)` in SQL) because the workspace has no
//! date-time crate (D-C1); the resolver arithmetic (`end + recovery`, `end - 7 days`, ...) is plain seconds and is therefore
//! identical to the legacy `timedelta` arithmetic on UTC datetimes.
//!
//! Complimentary grants (`billing/complimentary.py`, migration 0034): `Facts::complimentary` is `organization_subscriptions.complimentary_grant_id IS NOT NULL`;
//! `period_end` is then the grant's expiry. AEIV client/signing/events/lifecycle/reconcile/scheduler live in `aeiv.rs`, grants in `complimentary.rs`.
//!
//! STATUS: pure resolver and its tests compile and pass; the SQL helpers are unverified against a real PostgreSQL.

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

    /// The inverse of [`Status::as_str`] (a stored `subscription_status`).
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "TRIAL_ACTIVE" => Self::TrialActive,
            "TRIAL_EXPIRED" => Self::TrialExpired,
            "ACTIVE" => Self::Active,
            "RENEWAL_DUE" => Self::RenewalDue,
            "PAYMENT_PENDING" => Self::PaymentPending,
            "PAST_DUE" => Self::PastDue,
            "SUSPENDED" => Self::Suspended,
            "CANCELLED" => Self::Cancelled,
            "DELETION_PENDING" => Self::DeletionPending,
            "DELETED" => Self::Deleted,
            _ => return None,
        })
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
    /// An owner-authorized grant is on record (`period_end` is its expiry). It never renews and nobody pays, so it skips the
    /// renewal-reminder and payment-pending states; when it runs out it ends like a cancelled plan.
    pub complimentary: bool,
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

/// `has_period`: a subscription period (paid by AEIV, or granted) is on record. While one is, the free-trial date is irrelevant.
pub fn has_period(f: &Facts) -> bool {
    (f.aeiv_subscription_id
        .as_deref()
        .is_some_and(|s| !s.is_empty())
        || f.complimentary)
        && f.period_end.is_some()
}

fn anchor(f: &Facts) -> Option<f64> {
    if has_period(f) {
        return f.period_end;
    }
    f.trial_ends_at
}

/// The anchor (`period_end` for a paid or complimentary period, else `trial_ends_at`) as SQL over `organization_subscriptions`.
pub const ANCHOR_SQL: &str = "CASE WHEN (aeiv_subscription_id IS NOT NULL OR complimentary_grant_id IS NOT NULL) AND current_period_end IS NOT NULL THEN current_period_end ELSE trial_ends_at END";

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
    let paid = has_period(f);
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
        if f.complimentary {
            return res(Status::Active, Some(end));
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
        if f.complimentary || ended {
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
    subscription_status, last_event_version, last_event_id, last_payment_reference, complimentary_grant_id::text AS complimentary_grant_id \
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
        complimentary: row
            .try_get::<Option<String>, _>("complimentary_grant_id")?
            .is_some(),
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
    let sql = "SELECT s.aeiv_subscription_id, s.aeiv_status, s.cancel_at_period_end, s.subscription_status, s.complimentary_grant_id::text AS complimentary_grant_id, \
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

/// `entitlement.Entitlement` (the fields the routes and CLIs read; instants are epoch seconds).
#[derive(Clone, Debug)]
pub struct Entitlement {
    pub org_id: String,
    pub status: Status,
    pub access: bool,
    pub member_limit: i64,
    pub active_members: i64,
    pub reserved_invitations: i64,
    pub over_limit: bool,
    pub plan_type: Option<String>,
    pub trial_ends_at: Option<f64>,
    pub current_period_start: Option<f64>,
    pub current_period_end: Option<f64>,
    pub next_billing_date: Option<f64>,
    pub cancel_at_period_end: bool,
    pub suspend_at: Option<f64>,
    pub delete_at: Option<f64>,
    pub resolution: Resolution,
    pub complimentary: bool,
    /// An AEIV subscription is on record (as opposed to trial / complimentary).
    pub paid: bool,
}

impl Entitlement {
    /// `TRIAL | PAID | COMPLIMENTARY`. Derived from the stored facts, never stored separately.
    pub fn subscription_type(&self) -> &'static str {
        subscription_type(self.complimentary, self.paid)
    }

    pub fn available_seats(&self) -> i64 {
        (self.member_limit - self.active_members - self.reserved_invitations).max(0)
    }
}

pub fn subscription_type(complimentary: bool, paid: bool) -> &'static str {
    if complimentary {
        "COMPLIMENTARY"
    } else if paid {
        "PAID"
    } else {
        "TRIAL"
    }
}

/// `entitlement.get_entitlement` (no lock; creates the trial row first when the org predates billing). Clock = the database's.
pub async fn get_entitlement(tx: &mut Tx, org_id: &str, policy: &Policy) -> ApiResult<Entitlement> {
    let row = match sqlx::query(SELECT_SUBSCRIPTION)
        .bind(org_id)
        .fetch_optional(tx.conn())
        .await?
    {
        Some(r) => r,
        None => {
            create_trial(tx, org_id, policy).await?;
            sqlx::query(SELECT_SUBSCRIPTION)
                .bind(org_id)
                .fetch_one(tx.conn())
                .await?
        }
    };
    let now = db_now(tx).await?;
    let facts = facts_from_row(&row)?;
    let r = resolve(&facts, now, policy);
    let (active, reserved) = count_seats(tx, org_id, None).await?;
    let limit = i64::from(row.try_get::<i32, _>("member_limit")?);
    Ok(Entitlement {
        org_id: org_id.to_owned(),
        status: r.status,
        access: r.access,
        member_limit: limit,
        active_members: active,
        reserved_invitations: reserved,
        over_limit: active > limit,
        plan_type: row.try_get("plan_type")?,
        trial_ends_at: row.try_get("trial_ends_at")?,
        current_period_start: row.try_get("current_period_start")?,
        current_period_end: row.try_get("current_period_end")?,
        next_billing_date: row.try_get("next_billing_date")?,
        cancel_at_period_end: facts.cancel_at_period_end,
        suspend_at: r.suspend_at,
        delete_at: r.delete_at,
        resolution: r,
        complimentary: facts.complimentary,
        paid: facts
            .aeiv_subscription_id
            .as_deref()
            .is_some_and(|s| !s.is_empty()),
    })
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

    /// UTC instant -> epoch seconds (the `U(y, m, d, h)` helper of the legacy test file).
    fn u(y: i64, m: i64, d: i64, h: i64) -> f64 {
        let (yy, mm) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
        let era = yy.div_euclid(400);
        let yoe = yy - era * 400;
        let doy = (153 * mm + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        (days * 86_400 + h * 3_600) as f64
    }

    #[test]
    fn epoch_helper_is_exact() {
        assert_eq!(u(1970, 1, 1, 0), 0.0);
        assert_eq!(u(2026, 11, 23, 9), 1_795_424_400.0);
        assert_eq!(u(2000, 3, 1, 0), 951_868_800.0);
    }

    fn comp(end: f64) -> Facts {
        // The free trial ENDED long ago; only the grant keeps the org alive.
        Facts {
            trial_ends_at: Some(u(2026, 11, 27, 0)),
            period_end: Some(end),
            complimentary: true,
            ..Facts::default()
        }
    }

    fn st(f: &Facts, now: f64) -> Status {
        resolve(f, now, &Policy::default()).status
    }

    #[test]
    fn complimentary_is_active_for_its_whole_year_even_after_the_trial_date() {
        let p = Policy::default();
        let f = comp(u(2027, 11, 23, 0));
        assert_eq!(st(&f, u(2026, 11, 23, 0)), Status::Active);
        assert_eq!(st(&f, u(2026, 11, 28, 0)), Status::Active);
        assert_eq!(st(&f, u(2026, 12, 10, 0)), Status::Active);
        assert_eq!(st(&f, u(2027, 11, 22, 23)), Status::Active);
        assert!(resolve(&f, u(2027, 6, 1, 0), &p).access);
    }

    #[test]
    fn grant_resolution_dates_derive_from_the_grant_not_the_trial() {
        // The production scenario: trial ended 2026-11-27, grant live until 2027-11-23.
        let p = Policy::default();
        let end = u(2027, 11, 23, 0);
        let r = resolve(&comp(end), u(2026, 11, 28, 0), &p);
        assert_eq!(r.status, Status::Active);
        assert!(r.access);
        assert_eq!(r.ends_at, Some(end));
        assert_eq!(r.suspend_at, Some(u(2027, 11, 25, 0)));
        assert_eq!(r.delete_at, Some(u(2027, 11, 30, 0)));
        // ... which is the same answer as the pre-grant resolver gave for the same trial: DELETION_PENDING at 2026-12-04.
        let trial = Facts {
            trial_ends_at: Some(u(2026, 11, 27, 0)),
            ..Facts::default()
        };
        assert_eq!(
            resolve(&trial, u(2026, 11, 28, 0), &p).delete_at,
            Some(u(2026, 12, 4, 0))
        );
    }

    #[test]
    fn complimentary_never_asks_for_a_renewal_or_a_payment() {
        let f = comp(u(2027, 11, 23, 0));
        assert_eq!(st(&f, u(2027, 11, 20, 0)), Status::Active);
        assert_eq!(st(&f, u(2027, 11, 22, 23)), Status::Active);
        assert_eq!(st(&f, u(2027, 11, 23, 0)), Status::Cancelled);
        assert!(resolve(&f, u(2027, 11, 24, 0), &Policy::default()).access);
        // next_change_at inside the period is the end itself (a paid plan would say "remind at end - 7 days").
        assert_eq!(
            resolve(&f, u(2027, 11, 1, 0), &Policy::default()).next_change_at,
            Some(u(2027, 11, 23, 0))
        );
    }

    #[test]
    fn complimentary_expiry_is_enforced_like_any_ended_plan() {
        let p = Policy::default();
        let f = comp(u(2027, 11, 23, 0));
        assert_eq!(st(&f, u(2027, 11, 25, 0)), Status::Suspended);
        assert!(!resolve(&f, u(2027, 11, 25, 0), &p).access);
        assert_eq!(st(&f, u(2027, 11, 30, 0)), Status::DeletionPending);
        // The boundaries: suspend_at = end + 48 h; warn = end + 7 d - 24 h.
        assert_eq!(st(&f, u(2027, 11, 24, 23)), Status::Cancelled);
        assert_eq!(st(&f, u(2027, 11, 29, 0)), Status::DeletionPending);
        assert_eq!(st(&f, u(2027, 11, 28, 23)), Status::Suspended);
    }

    #[test]
    fn a_grant_that_has_not_started_yet_resolves_exactly_like_a_live_one() {
        // The resolver has no "start" fact (the grant row's `activated_at` is never read by it): any instant before the end is ACTIVE.
        let f = comp(u(2027, 11, 23, 0));
        assert_eq!(st(&f, u(2026, 1, 1, 0)), Status::Active);
    }

    #[test]
    fn a_revoked_grant_ends_at_the_revocation_instant() {
        // revoke() sets current_period_end = LEAST(period_end, revoked_at).
        let p = Policy::default();
        let revoked_at = u(2026, 12, 3, 9);
        let f = comp(revoked_at);
        assert_eq!(st(&f, revoked_at - 1.0), Status::Active);
        let r = resolve(&f, revoked_at + 3_600.0, &p);
        assert_eq!((r.status, r.access), (Status::Cancelled, true));
        assert_eq!(r.suspend_at, Some(u(2026, 12, 5, 9)));
        assert_eq!(r.delete_at, Some(u(2026, 12, 10, 9)));
        assert_eq!(st(&f, u(2026, 12, 6, 0)), Status::Suspended);
        assert!(!resolve(&f, u(2026, 12, 6, 0), &p).access);
    }

    #[test]
    fn a_grant_row_without_a_period_end_falls_back_to_the_trial_dates() {
        let f = Facts {
            trial_ends_at: Some(u(2026, 11, 27, 0)),
            complimentary: true,
            ..Facts::default()
        };
        assert_eq!(st(&f, u(2026, 11, 28, 0)), Status::TrialExpired);
        assert_eq!(st(&f, u(2026, 11, 20, 0)), Status::TrialActive);
    }

    #[test]
    fn a_trial_without_a_grant_is_unchanged() {
        let f = Facts {
            trial_ends_at: Some(u(2026, 11, 27, 0)),
            ..Facts::default()
        };
        assert_eq!(st(&f, u(2026, 11, 28, 0)), Status::TrialExpired);
        assert_eq!(st(&f, u(2026, 12, 5, 0)), Status::DeletionPending);
    }

    #[test]
    fn an_aeiv_period_beats_the_trial_and_a_deleted_flag_beats_a_grant() {
        // A paid org whose trial ended is still ACTIVE (aeiv path unchanged) ...
        let paid = Facts {
            trial_ends_at: Some(u(2026, 11, 8, 0)),
            aeiv_subscription_id: Some("sub_A".into()),
            aeiv_status: Some("active".into()),
            period_end: Some(u(2027, 1, 1, 0)),
            ..Facts::default()
        };
        assert_eq!(st(&paid, u(2026, 11, 23, 0)), Status::Active);
        assert_eq!(st(&paid, u(2026, 12, 28, 0)), Status::RenewalDue);
        // ... and DELETED is terminal even with a grant.
        let deleted = Facts {
            deleted: true,
            ..comp(u(2027, 11, 23, 0))
        };
        assert_eq!(st(&deleted, u(2026, 12, 1, 0)), Status::Deleted);
    }

    #[test]
    fn status_parse_round_trips_and_subscription_type_is_derived() {
        for s in [
            Status::TrialActive,
            Status::TrialExpired,
            Status::Active,
            Status::RenewalDue,
            Status::PaymentPending,
            Status::PastDue,
            Status::Suspended,
            Status::Cancelled,
            Status::DeletionPending,
            Status::Deleted,
        ] {
            assert_eq!(Status::parse(s.as_str()), Some(s));
        }
        assert_eq!(Status::parse("nope"), None);
        assert_eq!(subscription_type(true, false), "COMPLIMENTARY");
        assert_eq!(subscription_type(true, true), "COMPLIMENTARY");
        assert_eq!(subscription_type(false, true), "PAID");
        assert_eq!(subscription_type(false, false), "TRIAL");
    }

    #[test]
    fn every_query_that_builds_facts_selects_the_grant_column() {
        assert!(SELECT_SUBSCRIPTION.contains("complimentary_grant_id"));
        assert!(ANCHOR_SQL.contains("complimentary_grant_id IS NOT NULL"));
    }
}
