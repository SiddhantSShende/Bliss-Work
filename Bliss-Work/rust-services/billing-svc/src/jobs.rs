//! The two CLI jobs (`app/jobs/run_renewals.py`, `app/jobs/run_reconciliation.py`).
//!
//! `billing-svc run-renewals [--dry-run]`: debits each due membership (see `renewal`); `--dry-run` reports what
//! would be charged without debiting, writing a run row, or advancing a date. Always exits 0 once it ran (a
//! membership that cannot afford its renewal is logged, not a failure), like legacy. Any other argument is
//! ignored, like legacy (`"--dry-run" in sys.argv`).
//!
//! `billing-svc run-reconciliation [--dry-run] [--max-age-minutes N] [--limit N]` (defaults 15 and 50):
//! resolves ambiguous order creations FIRST (a purchase with no order id at all cannot be found by the payment
//! scan), then reconciles stale pending purchases. argparse semantics: `--opt=value` and unique-prefix
//! abbreviations are accepted; an unknown option or bad value is exit status 2 with a usage line.
//!
//! Neither job runs migrations or starts the outbox worker (legacy did not); rows they enqueue are published by
//! the running service. Scheduling is NOT wired by this change (legacy had no production unit either).
//!
//! STATUS: written without a compiler; never compiled or executed.

use crate::error::Res;
use crate::log_event;
use crate::reconciliation::{
    DEFAULT_LIMIT, DEFAULT_MAX_AGE_MINUTES, reconcile_stale_purchases,
    resolve_ambiguous_order_creations,
};
use crate::renewal::run_due_renewals;
use crate::state::JobDeps;

pub async fn run_renewals(deps: &JobDeps, dry_run: bool) -> Res<()> {
    let outcomes = run_due_renewals(deps, None, dry_run).await?;
    let mut failures = 0usize;
    for o in &outcomes {
        log_event!(
            info,
            "renewal_outcome",
            org_id = o.org_id,
            user_id = o.user_id,
            status = o.status,
            credits_due = o.credits_due,
            reason = o.reason,
            dry_run = dry_run
        );
        if matches!(o.status, "insufficient_funds" | "suspended") {
            failures += 1;
        }
    }
    log_event!(
        info,
        "renewal_run_complete",
        total = outcomes.len(),
        insufficient_funds = failures,
        dry_run = dry_run
    );
    Ok(())
}

pub async fn run_reconciliation(
    deps: &JobDeps,
    dry_run: bool,
    max_age_minutes: i64,
    limit: i64,
) -> Res<()> {
    let mut results = resolve_ambiguous_order_creations(deps, dry_run, limit).await?;
    results.extend(reconcile_stale_purchases(deps, dry_run, max_age_minutes, limit).await?);
    for r in &results {
        log_event!(
            info,
            "reconciliation_outcome",
            purchase_id = r.purchase_id,
            gateway_order_id = r.gateway_order_id,
            action = r.action,
            dry_run = dry_run
        );
    }
    log_event!(
        info,
        "reconciliation_job_complete",
        total = results.len(),
        dry_run = dry_run
    );
    Ok(())
}

/// `run_renewals`: only the presence of `--dry-run` matters.
pub fn parse_renewals_args(args: &[String]) -> bool {
    args.iter().any(|a| a == "--dry-run")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReconciliationArgs {
    pub dry_run: bool,
    pub max_age_minutes: i64,
    pub limit: i64,
}

impl Default for ReconciliationArgs {
    fn default() -> Self {
        Self {
            dry_run: false,
            max_age_minutes: DEFAULT_MAX_AGE_MINUTES,
            limit: DEFAULT_LIMIT,
        }
    }
}

const REC_OPTIONS: [&str; 3] = ["--dry-run", "--max-age-minutes", "--limit"];

fn resolve_option(name: &str) -> Result<&'static str, String> {
    if let Some(exact) = REC_OPTIONS.iter().copied().find(|o| *o == name) {
        return Ok(exact);
    }
    let matches: Vec<&'static str> = REC_OPTIONS
        .iter()
        .copied()
        .filter(|o| o.starts_with(name))
        .collect();
    match matches.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!("unrecognized arguments: {name}")),
        _ => Err(format!("ambiguous option: {name}")),
    }
}

/// argparse over `--dry-run`, `--max-age-minutes int`, `--limit int`.
pub fn parse_reconciliation_args(args: &[String]) -> Result<ReconciliationArgs, String> {
    let mut parsed = ReconciliationArgs::default();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_owned())),
            _ => (arg.as_str(), None),
        };
        match resolve_option(name)? {
            "--dry-run" => {
                if inline.is_some() {
                    return Err("argument --dry-run: ignored explicit argument".to_owned());
                }
                parsed.dry_run = true;
            }
            option => {
                let raw = match inline {
                    Some(v) => v,
                    None => iter
                        .next()
                        .cloned()
                        .ok_or_else(|| format!("argument {option}: expected one argument"))?,
                };
                let value = bliss_config::py::parse_int(&raw)
                    .ok_or_else(|| format!("argument {option}: invalid int value: '{raw}'"))?;
                if option == "--limit" {
                    parsed.limit = value;
                } else {
                    parsed.max_age_minutes = value;
                }
            }
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn renewals_only_look_for_the_dry_run_flag() {
        assert!(parse_renewals_args(&v(&["--dry-run"])));
        assert!(parse_renewals_args(&v(&["x", "--dry-run", "y"])));
        assert!(!parse_renewals_args(&v(&["--dry"])));
        assert!(!parse_renewals_args(&[]));
    }

    #[test]
    fn reconciliation_args_follow_argparse() {
        assert_eq!(
            parse_reconciliation_args(&[]).unwrap(),
            ReconciliationArgs::default()
        );
        let a =
            parse_reconciliation_args(&v(&["--dry-run", "--max-age-minutes", "30", "--limit=100"]))
                .unwrap();
        assert_eq!(
            a,
            ReconciliationArgs {
                dry_run: true,
                max_age_minutes: 30,
                limit: 100
            }
        );
        let abbreviated =
            parse_reconciliation_args(&v(&["--dry", "--max", "5", "--li", "7"])).unwrap();
        assert_eq!(
            abbreviated,
            ReconciliationArgs {
                dry_run: true,
                max_age_minutes: 5,
                limit: 7
            }
        );
        assert!(parse_reconciliation_args(&v(&["--bogus"])).is_err());
        assert!(parse_reconciliation_args(&v(&["--limit"])).is_err());
        assert!(parse_reconciliation_args(&v(&["--limit", "x"])).is_err());
        assert!(parse_reconciliation_args(&v(&["--dry-run=1"])).is_err());
    }
}
