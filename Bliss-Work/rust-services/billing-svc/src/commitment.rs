//! Credit enforcement for membership/role provisioning (port of `app/membership_commitment.py`), called by
//! auth-svc through the internal routes.
//!
//! This gates MEMBERSHIP CHANGES, not monthly billing: it never debits `billing_accounts` and writes no
//! `credit_ledger` row. It decides whether the org can afford the PROJECTED next-renewal commitment a change
//! would create and records it in `org_membership_billing.pending_monthly_credits`; the charge happens at renewal.
//!
//! * Concurrency: locks the org's `billing_accounts` row `FOR UPDATE` before computing the projected total,
//!   inside ONE short transaction supplied by the route (released at commit/rollback before the HTTP response).
//! * Idempotency is structural: the projected total EXCLUDES this (org, user)'s own row before adding the new
//!   cost, so the same (org, user, role) twice recomputes and writes the same result.
//! * Trial/anchor columns are set only on a genuine first INSERT; a rejoin of a `removed` row starts a fresh
//!   ACTIVE cycle on the existing cadence (next anchored date strictly after now: no back-charge for the gap) and
//!   keeps the old trial timestamps, so a trial can never be granted twice.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;

use crate::error::{Fail, Res};
use crate::pyval::number_as_int;
use crate::renewal::next_period_after;
use crate::store::catalog;
use crate::store::ledger as ledger_db;
use crate::store::membership as db;
use crate::timeutil::UtcTime;

/// The result of `apply_membership_commitment`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commitment {
    /// The commitment was written (`ok=True`).
    Committed { projected_total: i64, balance: i64 },
    /// `ok=False`: nothing was written; the caller must not proceed (HTTP 402).
    Unaffordable { projected_total: i64, balance: i64 },
    /// `UnknownRoleError` (HTTP 400): the role has no pricing key, or the pricing row is missing/non-numeric
    /// (fail closed: a misconfiguration, never a guessed cost).
    UnknownRole,
}

fn pricing_key_for_role(role: &str) -> Option<&'static str> {
    match role {
        "org_admin" => Some("admin_monthly_credits"),
        "member" => Some("member_monthly_credits"),
        _ => None,
    }
}

async fn monthly_cost_for_role(tx: &mut Tx, role: &str) -> Res<Option<i64>> {
    let Some(key) = pricing_key_for_role(role) else {
        return Ok(None);
    };
    let value = catalog::pricing_value(tx, key).await?;
    Ok(value.as_ref().and_then(number_as_int))
}

pub async fn apply_membership_commitment(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    role: &str,
) -> Res<Commitment> {
    let Some(cost) = monthly_cost_for_role(tx, role).await? else {
        return Ok(Commitment::UnknownRole);
    };

    let balance = match ledger_db::lock_account(tx, org_id).await? {
        Some(b) => b,
        None => {
            ledger_db::create_account_if_absent(tx, org_id).await?;
            ledger_db::lock_account(tx, org_id)
                .await?
                .ok_or_else(|| Fail::unexpected("billing account missing after insert"))?
        }
    };

    let others_total = db::others_projected_total(tx, org_id, user_id).await?;
    let projected_total = others_total.saturating_add(cost);
    if projected_total > balance {
        return Ok(Commitment::Unaffordable {
            projected_total,
            balance,
        });
    }

    let existing = db::existing_membership(tx, org_id, user_id).await?;
    match existing {
        None => {
            db::insert_membership(tx, org_id, user_id, cost).await?;
            db::init_trial(tx, org_id, user_id).await?;
        }
        Some(existing) if existing.status == "removed" => {
            // Rejoin: rebuild cycle state explicitly; never inherit a stale suspension or a past renewal date.
            let now = UtcTime::now();
            let anchor_day = match (existing.anchor_day, existing.trial_started_day) {
                (Some(a), _) => i64::from(a),
                (None, Some(d)) => i64::from(d),
                (None, None) => i64::from(now.day()),
            };
            let next_renewal_at = next_period_after(now, anchor_day)
                .ok_or_else(|| Fail::unexpected("invalid renewal anchor"))?;
            db::rejoin(
                tx,
                org_id,
                user_id,
                cost,
                next_renewal_at,
                i16::try_from(anchor_day).unwrap_or(31),
            )
            .await?;
        }
        Some(_) => {
            // Role change or idempotent retry: only the projected cost and commitment status change.
            db::update_commitment(tx, org_id, user_id, cost).await?;
        }
    }
    Ok(Commitment::Committed {
        projected_total,
        balance,
    })
}

/// `release_membership_commitment`: no refund, no ledger entry; the member stops counting toward the projected
/// commitment and leaves the renewal schedule. Idempotent.
pub async fn release_membership_commitment(tx: &mut Tx, org_id: &str, user_id: &str) -> Res<()> {
    db::release(tx, org_id, user_id).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_known_roles_have_pricing_keys() {
        assert_eq!(
            pricing_key_for_role("org_admin"),
            Some("admin_monthly_credits")
        );
        assert_eq!(
            pricing_key_for_role("member"),
            Some("member_monthly_credits")
        );
        assert_eq!(pricing_key_for_role("superuser"), None);
        assert_eq!(pricing_key_for_role(""), None);
    }
}
