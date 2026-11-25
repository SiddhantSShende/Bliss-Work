//! Per-membership renewal (port of `app/renewal.py`): each membership has its own trial/anchor and is charged on
//! its own cycle, independent of any other membership in the org. UTC throughout.
//!
//! * Anchor: `org_membership_billing.anchor_day` (set once at trial start, never recomputed). A period's date is
//!   `clamp_day(year, month, anchor_day)`: a day-31 membership renews on the 28th/29th/30th in a short month and
//!   goes back to the 31st when it can.
//! * Concurrency/idempotency: `SELECT ... FOR UPDATE` on the membership row serializes attempts at one
//!   membership; `membership_renewal_runs (org_id, user_id, period_start)` guards against double charging.
//!   Only a `processed` run short-circuits the period; an `insufficient_funds` run is a record of a failed
//!   attempt, so later passes can suspend at the grace deadline or recover after a top-up.
//! * Grace/suspension: a first unfunded miss -> `grace` with `grace_deadline = now + grace_period_days`
//!   (`billing_pricing`, default 7) and a `membership.grace_started` event; unfunded at the deadline ->
//!   `suspended` and `membership.suspended`; a funded pass renews and reactivates.
//! * No back-charge for a gap: recovering from grace/suspended charges ONE outstanding period and advances the
//!   anchor past `now`; active memberships keep catch-up behaviour for ordinary scheduler downtime.
//!
//! The org-level tables `org_billing_state` / `billing_renewal_runs` are unused relics (only
//! `ensure_org_billing_state` still writes the former).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde_json::json;
use uuid::Uuid;

use crate::error::{Fail, Res};
use crate::exemptions::Exemptions;
use crate::ledger::{self, DebitRequest};
use crate::pyval::number_as_int;
use crate::state::JobDeps;
use crate::store::membership as db;
use crate::store::outbox::{BILLING_EVENTS_TOPIC, enqueue};
use crate::store::{Purpose, Scope, catalog, org_scope};
use crate::timeutil::{UtcTime, days_in_month};

const DEFAULT_GRACE_PERIOD_DAYS: i64 = 7;
/// A guard so a corrupted anchor can never spin forever.
const MAX_ADVANCE_STEPS: u32 = 10_000;

/// `clamp_day`: `min(day, last day of the month)`.
pub fn clamp_day(year: i64, month: u32, day: i64) -> i64 {
    day.min(i64::from(days_in_month(year, month)))
}

/// `period_at`: midnight UTC of the clamped anchor day. `None` when the anchor is not a valid day (Python's
/// `datetime(...)` raises `ValueError`, an unhandled error).
pub fn period_at(year: i64, month: u32, anchor_day: i64) -> Option<UtcTime> {
    if anchor_day < 1 {
        return None;
    }
    let day = u32::try_from(clamp_day(year, month, anchor_day)).ok()?;
    Some(UtcTime::from_ymd(year, month, day))
}

/// `next_period` from a (year, month): the anchored date in the FOLLOWING month.
pub fn next_period_ym(year: i64, month: u32, anchor_day: i64) -> Option<UtcTime> {
    // total = month - 1 + 1; year += total // 12; month = total % 12 + 1
    let total = i64::from(month);
    let next_year = year + total / 12;
    let next_month = u32::try_from(total % 12 + 1).ok()?;
    period_at(next_year, next_month, anchor_day)
}

pub fn next_period(current: UtcTime, anchor_day: i64) -> Option<UtcTime> {
    next_period_ym(current.year(), current.month(), anchor_day)
}

/// `next_period_after`: the first anchored renewal date strictly after `current` (used on rejoin).
pub fn next_period_after(current: UtcTime, anchor_day: i64) -> Option<UtcTime> {
    let candidate = period_at(current.year(), current.month(), anchor_day)?;
    if candidate <= current {
        next_period(candidate, anchor_day)
    } else {
        Some(candidate)
    }
}

/// `while next_due <= now: next_due = next_period(next_due)`.
fn advance_past(mut next_due: UtcTime, now: UtcTime, anchor_day: i64) -> Res<UtcTime> {
    let mut steps = 0;
    while next_due <= now {
        next_due = next_period(next_due, anchor_day)
            .ok_or_else(|| Fail::unexpected("invalid renewal anchor"))?;
        steps += 1;
        if steps > MAX_ADVANCE_STEPS {
            return Err(Fail::unexpected("renewal date advance did not converge"));
        }
    }
    Ok(next_due)
}

async fn grace_period_days(tx: &mut Tx) -> Res<i64> {
    let value = catalog::pricing_value(tx, "grace_period_days").await?;
    Ok(value
        .as_ref()
        .and_then(number_as_int)
        .unwrap_or(DEFAULT_GRACE_PERIOD_DAYS))
}

/// `ensure_org_billing_state`: populate-only bookkeeping for the legacy org-level anchor. `(year, month, day)`
/// is the LOCAL calendar date of the `createdAt` the caller supplied. Idempotent (`ON CONFLICT DO NOTHING`).
pub async fn ensure_org_billing_state(
    tx: &mut Tx,
    org_id: &str,
    year: i64,
    month: u32,
    day: u32,
) -> Res<()> {
    let anchor_day = i64::from(day);
    let first_due = next_period_ym(year, month, anchor_day)
        .ok_or_else(|| Fail::unexpected("invalid anchor"))?;
    db::ensure_org_billing_state(
        tx,
        org_id,
        i16::try_from(anchor_day).unwrap_or(31),
        first_due,
    )
    .await?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenewalOutcome {
    pub org_id: String,
    pub user_id: String,
    /// `processed` | `insufficient_funds` | `suspended` | `skipped`.
    pub status: &'static str,
    pub credits_due: i64,
    pub reason: Option<String>,
}

impl RenewalOutcome {
    fn new(
        org: &str,
        user: &str,
        status: &'static str,
        credits_due: i64,
        reason: Option<&str>,
    ) -> Self {
        Self {
            org_id: org.to_owned(),
            user_id: user.to_owned(),
            status,
            credits_due,
            reason: reason.map(str::to_owned),
        }
    }
}

fn membership_event(
    kind: &str,
    org_id: &str,
    user_id: &str,
    period_start: UtcTime,
) -> serde_json::Value {
    json!({
        "kind": kind,
        "orgId": org_id,
        "userId": user_id,
        "periodStart": period_start.isoformat(),
    })
}

/// `run_renewal_for_membership`.
pub async fn run_renewal_for_membership(
    tx: &mut Tx,
    exemptions: &Exemptions,
    org_id: &str,
    user_id: &str,
    now: UtcTime,
    dry_run: bool,
) -> Res<RenewalOutcome> {
    let Some(row) = db::lock_membership(tx, org_id, user_id).await? else {
        return Ok(RenewalOutcome::new(
            org_id,
            user_id,
            "skipped",
            0,
            Some("no_membership_billing"),
        ));
    };
    if row.status != "active" {
        // Removed (or otherwise non-active) commitments are never charged, whatever the stale cycle/date say.
        let reason = format!("membership_{}", row.status);
        return Ok(RenewalOutcome::new(
            org_id,
            user_id,
            "skipped",
            0,
            Some(&reason),
        ));
    }
    let Some(next_renewal_at) = row.next_renewal_at else {
        return Ok(RenewalOutcome::new(
            org_id,
            user_id,
            "skipped",
            0,
            Some("no_next_renewal"),
        ));
    };
    if next_renewal_at > now {
        return Ok(RenewalOutcome::new(
            org_id,
            user_id,
            "skipped",
            0,
            Some("not_due"),
        ));
    }
    let anchor_day = row
        .anchor_day
        .map_or_else(|| i64::from(next_renewal_at.day()), i64::from);

    let period_start = next_renewal_at;
    let period_end = next_period(period_start, anchor_day)
        .ok_or_else(|| Fail::unexpected("invalid renewal anchor"))?;
    let cost = row.pending_monthly_credits.unwrap_or(row.monthly_credits);
    let cycle = row.cycle_status.as_str();

    if let Some((status, credits_due)) = db::renewal_run(tx, org_id, user_id, period_start).await?
        && status == "processed"
    {
        // The period is genuinely finished. A prior "processed" run may have crashed after the run row but
        // before advancing next_renewal_at: advance it now, and repair state the old code left behind.
        if !dry_run {
            if matches!(cycle, "grace" | "suspended") {
                let next_due = advance_past(period_end, now, anchor_day)?;
                db::advance_processed_and_reactivate(tx, org_id, user_id, period_start, next_due)
                    .await?;
            } else {
                db::advance_processed(tx, org_id, user_id, period_start, period_end).await?;
            }
        }
        return Ok(RenewalOutcome::new(
            org_id,
            user_id,
            "skipped",
            credits_due,
            Some("already_processed"),
        ));
    }
    // An existing `insufficient_funds` row means attempted-and-not-charged, NOT finished: fall through.

    if dry_run {
        return Ok(RenewalOutcome::new(
            org_id,
            user_id,
            "processed",
            cost,
            Some("dry_run"),
        ));
    }

    let grace_expired = cycle == "grace" && row.grace_deadline.is_some_and(|g| g <= now);
    let period_iso = period_start.isoformat();

    let mut insufficient = false;
    if cost > 0 {
        let reference_id = format!("{user_id}:{period_iso}");
        let key = format!("membership_renewal:{org_id}:{user_id}:{period_iso}");
        let debit = ledger::debit_credits(
            tx,
            exemptions,
            DebitRequest {
                org_id,
                amount: cost,
                reason: "membership_renewal",
                reference_type: Some("membership_renewal"),
                reference_id: Some(&reference_id),
                idempotency_key: Some(&key),
                // A user-level exemption makes this renewal free; the ledger is the single enforcement point.
                user_id: Some(user_id),
                module_key: None,
                feature_key: None,
            },
        )
        .await;
        match debit {
            Ok(_) => {}
            Err(Fail::Insufficient(_)) => insufficient = true,
            Err(other) => return Err(other),
        }
    }

    if insufficient {
        if cycle == "suspended" {
            // Already suspended and still unfunded: no second suspension event, no state change.
            db::record_insufficient_run(
                tx,
                Uuid::now_v7(),
                org_id,
                user_id,
                period_start,
                period_end,
                cost,
            )
            .await?;
            return Ok(RenewalOutcome::new(
                org_id,
                user_id,
                "skipped",
                cost,
                Some("already_suspended"),
            ));
        }
        if grace_expired {
            db::suspend(tx, org_id, user_id).await?;
            db::record_insufficient_run(
                tx,
                Uuid::now_v7(),
                org_id,
                user_id,
                period_start,
                period_end,
                cost,
            )
            .await?;
            enqueue(
                tx,
                BILLING_EVENTS_TOPIC,
                &format!("{org_id}:{user_id}"),
                &membership_event("membership.suspended", org_id, user_id, period_start),
            )
            .await?;
            return Ok(RenewalOutcome::new(
                org_id,
                user_id,
                "suspended",
                cost,
                None,
            ));
        }
        if cycle != "grace" {
            let days = grace_period_days(tx).await?;
            db::start_grace(tx, org_id, user_id, now.add_days(days)).await?;
            enqueue(
                tx,
                BILLING_EVENTS_TOPIC,
                &format!("{org_id}:{user_id}"),
                &membership_event("membership.grace_started", org_id, user_id, period_start),
            )
            .await?;
        }
        // else: already in grace, deadline not yet passed: leave as is.
        db::record_insufficient_run(
            tx,
            Uuid::now_v7(),
            org_id,
            user_id,
            period_start,
            period_end,
            cost,
        )
        .await?;
        return Ok(RenewalOutcome::new(
            org_id,
            user_id,
            "insufficient_funds",
            cost,
            None,
        ));
    }

    // Success: promote pending -> current, advance the anchor, clear trial/grace/suspension. Recovering from
    // grace/suspension charges only this period and moves the anchor past `now`.
    let next_due = if matches!(cycle, "grace" | "suspended") {
        advance_past(period_end, now, anchor_day)?
    } else {
        period_end
    };
    db::renew_success(tx, org_id, user_id, cost, next_due).await?;
    db::mark_run_processed(
        tx,
        Uuid::now_v7(),
        org_id,
        user_id,
        period_start,
        period_end,
        cost,
    )
    .await?;
    Ok(RenewalOutcome::new(
        org_id,
        user_id,
        "processed",
        cost,
        None,
    ))
}

/// `run_due_renewals`: a new short transaction per membership, so one membership's lock is never held while
/// another is processed. The scan is cross-org (D-01 class S); per-membership work is org-scoped.
pub async fn run_due_renewals(
    deps: &JobDeps,
    now: Option<UtcTime>,
    dry_run: bool,
) -> Res<Vec<RenewalOutcome>> {
    let now = now.unwrap_or_else(UtcTime::now);
    let mut scan = deps
        .store
        .begin(Scope::System(Purpose::RenewalScan))
        .await?;
    let memberships = db::due_memberships(&mut scan, now).await?;
    scan.commit().await?;

    let mut outcomes = Vec::with_capacity(memberships.len());
    for (org_id, user_id) in memberships {
        let mut tx = deps.store.begin(org_scope(&org_id)?).await?;
        let outcome =
            run_renewal_for_membership(&mut tx, &deps.exemptions, &org_id, &user_id, now, dry_run)
                .await?;
        if dry_run {
            tx.rollback().await?;
        } else {
            tx.commit().await?;
        }
        outcomes.push(outcome);
    }
    Ok(outcomes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_31_clamps_in_short_months_and_returns() {
        assert_eq!(
            period_at(2026, 2, 31).unwrap().isoformat(),
            "2026-02-28T00:00:00+00:00"
        );
        assert_eq!(
            period_at(2028, 2, 31).unwrap().isoformat(),
            "2028-02-29T00:00:00+00:00"
        );
        assert_eq!(
            period_at(2026, 4, 31).unwrap().isoformat(),
            "2026-04-30T00:00:00+00:00"
        );
        assert_eq!(
            period_at(2026, 5, 31).unwrap().isoformat(),
            "2026-05-31T00:00:00+00:00"
        );
        assert!(period_at(2026, 5, 0).is_none());
    }

    #[test]
    fn next_period_rolls_the_year_and_keeps_the_anchor() {
        let jan31 = UtcTime::from_ymd(2026, 1, 31);
        let feb = next_period(jan31, 31).unwrap();
        assert_eq!(feb.isoformat(), "2026-02-28T00:00:00+00:00");
        let mar = next_period(feb, 31).unwrap();
        assert_eq!(mar.isoformat(), "2026-03-31T00:00:00+00:00");
        let dec = UtcTime::from_ymd(2026, 12, 15);
        assert_eq!(
            next_period(dec, 15).unwrap().isoformat(),
            "2027-01-15T00:00:00+00:00"
        );
        assert_eq!(
            next_period_ym(2026, 11, 30).unwrap().isoformat(),
            "2026-12-30T00:00:00+00:00"
        );
    }

    #[test]
    fn next_period_after_is_strictly_in_the_future() {
        let now = UtcTime::from_ymd(2026, 11, 23).add_micros(5_000_000);
        assert_eq!(
            next_period_after(now, 25).unwrap().isoformat(),
            "2026-11-25T00:00:00+00:00"
        );
        assert_eq!(
            next_period_after(now, 23).unwrap().isoformat(),
            "2026-12-23T00:00:00+00:00"
        );
        assert_eq!(
            next_period_after(now, 10).unwrap().isoformat(),
            "2026-12-10T00:00:00+00:00"
        );
        // exactly on the boundary is not "after"
        let on = UtcTime::from_ymd(2026, 11, 23);
        assert_eq!(
            next_period_after(on, 23).unwrap().isoformat(),
            "2026-12-23T00:00:00+00:00"
        );
    }

    #[test]
    fn advancing_past_now_charges_no_gap() {
        let start = UtcTime::from_ymd(2026, 1, 10);
        let now = UtcTime::from_ymd(2026, 6, 20);
        assert_eq!(
            advance_past(start, now, 10).unwrap().isoformat(),
            "2026-07-10T00:00:00+00:00"
        );
        assert_eq!(
            advance_past(UtcTime::from_ymd(2026, 8, 1), now, 1)
                .unwrap()
                .isoformat(),
            "2026-08-01T00:00:00+00:00"
        );
    }
}
