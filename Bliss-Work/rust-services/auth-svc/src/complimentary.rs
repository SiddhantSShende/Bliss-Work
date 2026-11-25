//! Owner-authorized complimentary subscriptions (no payment, no AEIV checkout): `billing/complimentary.py` and the CLI `jobs/grant_complimentary.py`.
//!
//! A grant turns an organization's entitlement row into an ACTIVE subscription with `seats` members and a fixed end date. It is the SAME entitlement
//! row and the SAME state machine every other plan uses: the grant adds one fact (`organization_subscriptions.complimentary_grant_id`, migration
//! 0034), the resolver reads it (`billing::Facts::complimentary`), and seat enforcement (`billing::reserve_seat`) therefore needs no special case.
//!
//! What a grant is NOT: it creates no AEIV subscription, no Razorpay reference, no invoice and no renewal. Nothing here talks to AEIV.
//!
//! There is intentionally NO HTTP route for this. Granting free service is a platform-owner decision, so it is reachable only through the CLI on the
//! host (`auth-svc grant-complimentary grant|revoke|show ...`), never as an endpoint an organization's own admins could call.
//!
//! Every function takes a caller-owned bypass-scope transaction and serialises on the organization's subscription row lock, so two concurrent grants
//! for one organization cannot both succeed.
//!
//! Instants are carried as epoch MICROseconds (`i64`) read and written exactly in SQL; the legacy `datetime` arithmetic is `crate::clock`.
//!
//! STATUS: the pure parts (validation, years arithmetic, CLI parsing, output shapes) are unit-tested; the SQL needs a real PostgreSQL to verify.

use serde_json::{Map, Value, json};
use sqlx::Row;

use crate::aeiv;
use crate::audit::write_audit;
use crate::billing::{self, Policy};
use crate::clock;
use crate::dbx;
use crate::error::ApiErr;
use crate::state::AppState;
use bliss_db::Tx;

pub const PRODUCT: &str = "blisswork";
pub const PLANS: [&str; 2] = ["monthly", "annual"];
pub const MAX_SEATS: i64 = 10_000;

/// A refused request (the message is safe to show the operator) or an internal failure.
#[derive(Debug)]
pub enum Error {
    Refused(String),
    Api(ApiErr),
}

impl From<ApiErr> for Error {
    fn from(e: ApiErr) -> Self {
        Self::Api(e)
    }
}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Self::Api(e.into())
    }
}

fn refuse<T>(m: impl Into<String>) -> Result<T, Error> {
    Err(Error::Refused(m.into()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Grant {
    pub id: String,
    pub org_id: String,
    pub plan_type: String,
    pub seats: i32,
    pub status: String,
    pub activated_at_us: i64,
    pub expires_at_us: i64,
    pub reason: String,
    pub granted_by: String,
}

impl Grant {
    /// The CLI's `_view`: legacy key order.
    pub fn view(&self) -> Map<String, Value> {
        let mut m = Map::new();
        for (k, v) in [
            ("grantId", json!(self.id)),
            ("orgId", json!(self.org_id)),
            ("product", json!(PRODUCT)),
            ("plan", json!(self.plan_type)),
            ("subscriptionType", json!("COMPLIMENTARY")),
            ("status", json!(self.status)),
            ("seats", json!(self.seats)),
            ("paymentAmountMinor", json!(0)),
            ("paymentStatus", json!("NOT_REQUIRED")),
            ("autoRenew", json!(false)),
            (
                "activatedAt",
                json!(clock::iso_from_micros(self.activated_at_us)),
            ),
            (
                "expiresAt",
                json!(clock::iso_from_micros(self.expires_at_us)),
            ),
            ("grantedBy", json!(self.granted_by)),
            ("reason", json!(self.reason)),
        ] {
            m.insert(k.to_owned(), v);
        }
        m
    }
}

/// `col` (a timestamptz) as exact epoch microseconds.
fn micros_sql(col: &str) -> String {
    format!(
        "(floor(extract(epoch FROM date_trunc('second', {col})))::bigint * 1000000 + (extract(microseconds FROM {col})::bigint % 1000000))"
    )
}

/// A `$n` bigint of epoch microseconds as a timestamptz.
fn ts_sql(n: usize) -> String {
    format!("(TIMESTAMPTZ 'epoch' + ${n}::bigint * interval '1 microsecond')")
}

fn grant_select() -> String {
    format!(
        "SELECT id::text AS id, org_id::text AS org_id, plan_type, seats, status, {} AS activated_us, {} AS expires_us, reason, granted_by FROM complimentary_grants",
        micros_sql("activated_at"),
        micros_sql("expires_at")
    )
}

fn grant_from_row(r: &sqlx::postgres::PgRow) -> Result<Grant, sqlx::Error> {
    Ok(Grant {
        id: r.try_get("id")?,
        org_id: r.try_get("org_id")?,
        plan_type: r.try_get("plan_type")?,
        seats: r.try_get("seats")?,
        status: r.try_get("status")?,
        activated_at_us: r.try_get("activated_us")?,
        expires_at_us: r.try_get("expires_us")?,
        reason: r.try_get("reason")?,
        granted_by: r.try_get("granted_by")?,
    })
}

/// The `grant()` argument checks that need no database, with the legacy messages.
pub fn validate_terms(plan_type: &str, seats: i64, years: i64, reason: &str) -> Result<(), String> {
    if !PLANS.contains(&plan_type) {
        return Err("plan must be one of ('monthly', 'annual')".to_owned());
    }
    if !(1..=MAX_SEATS).contains(&seats) {
        return Err(format!("seats must be between 1 and {MAX_SEATS}"));
    }
    if !(1..=10).contains(&years) {
        return Err("years must be between 1 and 10".to_owned());
    }
    if reason.trim().is_empty() {
        return Err("a reason is required for the audit trail".to_owned());
    }
    Ok(())
}

/// `str.casefold()` for the organization-name check (lower-case, `ß` -> `ss`; the rest of Unicode's full folding is not reproduced).
fn casefold(s: &str) -> String {
    s.trim().to_lowercase().replace('\u{df}', "ss")
}

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

async fn now_us(tx: &mut Tx) -> Result<i64, ApiErr> {
    Ok(sqlx::query_scalar::<_, i64>(&format!(
        "SELECT {} FROM (SELECT now() AS t) c",
        micros_sql("c.t")
    ))
    .fetch_one(tx.conn())
    .await?)
}

async fn active_grant(tx: &mut Tx, org_id: &str) -> Result<Option<Grant>, Error> {
    let row = sqlx::query(&format!(
        "{} WHERE org_id = $1::uuid AND product = $2 AND status = 'active' FOR UPDATE",
        grant_select()
    ))
    .bind(org_id)
    .bind(PRODUCT)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.as_ref().map(grant_from_row).transpose()?)
}

async fn grant_by_id(tx: &mut Tx, id: &str) -> Result<Grant, Error> {
    let row = sqlx::query(&format!("{} WHERE id = $1::uuid", grant_select()))
        .bind(id)
        .fetch_one(tx.conn())
        .await?;
    Ok(grant_from_row(&row)?)
}

pub struct GrantRequest<'a> {
    pub org_id: &'a str,
    pub seats: i64,
    pub granted_by: &'a str,
    pub reason: &'a str,
    pub plan_type: &'a str,
    pub years: i64,
    pub expect_org_name: Option<&'a str>,
}

/// Provision (or re-confirm) a grant. Returns `(grant, created)`.
///
/// Idempotent: asking again for the same organization/plan/seats while the grant is live returns it unchanged. A request that DIFFERS from the live
/// grant is refused rather than silently changing someone's subscription.
pub async fn grant(
    state: &AppState,
    tx: &mut Tx,
    req: &GrantRequest<'_>,
) -> Result<(Grant, bool), Error> {
    if let Err(m) = validate_terms(req.plan_type, req.seats, req.years, req.reason) {
        return refuse(m);
    }
    let oid = dbx::s(dbx::parse_uuid(req.org_id)?);
    let n = now_us(tx).await?;
    let policy = Policy::from_settings(&state.settings);

    let org: Option<String> =
        sqlx::query_scalar("SELECT name FROM orgs WHERE id = $1::uuid AND deleted_at IS NULL")
            .bind(&oid)
            .fetch_optional(tx.conn())
            .await?;
    let Some(org_name) = org else {
        return refuse("organization not found (or deleted)");
    };
    if let Some(expected) = req.expect_org_name
        && casefold(&org_name) != casefold(expected)
    {
        return refuse(format!(
            "organization name mismatch: expected {}, found {}",
            bliss_authz::py_repr(&json!(expected)),
            bliss_authz::py_repr(&json!(org_name))
        ));
    }

    // Serialises concurrent grants for this org.
    let sub = billing::lock_row(tx, &oid, &policy).await?;
    if let Some(existing) = active_grant(tx, &oid).await? {
        if existing.expires_at_us > n {
            if existing.plan_type == req.plan_type && i64::from(existing.seats) == req.seats {
                return Ok((existing, false));
            }
            return refuse(format!(
                "organization already has an active complimentary grant {} ({} seats, {}); revoke it first to change the terms",
                existing.id, existing.seats, existing.plan_type
            ));
        }
        sqlx::query("UPDATE complimentary_grants SET status = 'expired' WHERE id = $1::uuid")
            .bind(&existing.id)
            .execute(tx.conn())
            .await?;
    }
    if sub
        .try_get::<Option<String>, _>("aeiv_subscription_id")?
        .is_some_and(|s| !s.is_empty())
    {
        return refuse(
            "organization has an AEIV subscription on record; resolve that before granting a complimentary one",
        );
    }

    let gid = dbx::s(dbx::new_uuid());
    let expires = clock::add_years_micros(n, req.years);
    let reason = clip(req.reason.trim(), 1000);
    let granted_by = clip(req.granted_by, 200);
    sqlx::query(&format!(
        "INSERT INTO complimentary_grants (id, org_id, product, plan_type, seats, activated_at, expires_at, granted_by, reason) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, {}, {}, $8, $9)",
        ts_sql(6),
        ts_sql(7)
    ))
    .bind(&gid)
    .bind(&oid)
    .bind(PRODUCT)
    .bind(req.plan_type)
    .bind(i32::try_from(req.seats).unwrap_or(i32::MAX))
    .bind(n)
    .bind(expires)
    .bind(&granted_by)
    .bind(&reason)
    .execute(tx.conn())
    .await?;
    sqlx::query(&format!(
        "UPDATE organization_subscriptions SET complimentary_grant_id = $1::uuid, plan_type = $2, member_limit = $3, grants_access = true, aeiv_status = NULL, \
         current_period_start = {}, current_period_end = {}, next_billing_date = NULL, cancel_at_period_end = false, updated_at = now() WHERE org_id = $6::uuid",
        ts_sql(4),
        ts_sql(5)
    ))
    .bind(&gid)
    .bind(req.plan_type)
    .bind(i32::try_from(req.seats).unwrap_or(i32::MAX))
    .bind(n)
    .bind(expires)
    .bind(&oid)
    .execute(tx.conn())
    .await?;
    let tr = aeiv::recompute(state, tx, &oid, "complimentary_grant", None).await?;
    let created = grant_by_id(tx, &gid).await?;
    let meta = json!({
        "product": PRODUCT, "plan": req.plan_type, "subscriptionType": "COMPLIMENTARY", "seats": req.seats,
        "paymentAmountMinor": 0, "paymentStatus": "NOT_REQUIRED", "autoRenew": false,
        "activatedAt": clock::iso_from_micros(n), "expiresAt": clock::iso_from_micros(expires), "grantedBy": granted_by,
        "reason": reason, "statusBefore": tr.old, "statusAfter": tr.new});
    write_audit(
        tx,
        &oid,
        None,
        "billing.complimentary_granted",
        Some(&gid),
        Some(&meta),
    )
    .await?;
    Ok((created, true))
}

/// End the live grant now. The subscription then ends like any other: the usual short recovery window, then suspension. Nobody is removed and the
/// seat limit is left as it was, so nothing is lost by revoking by mistake and granting again.
pub async fn revoke(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    revoked_by: &str,
    reason: &str,
) -> Result<Grant, Error> {
    if reason.trim().is_empty() {
        return refuse("a reason is required for the audit trail");
    }
    let oid = dbx::s(dbx::parse_uuid(org_id)?);
    let n = now_us(tx).await?;
    billing::lock_row(tx, &oid, &Policy::from_settings(&state.settings)).await?;
    let Some(existing) = active_grant(tx, &oid).await? else {
        return refuse("organization has no active complimentary grant");
    };
    let reason = clip(reason.trim(), 1000);
    let revoked_by = clip(revoked_by, 200);
    sqlx::query(&format!(
        "UPDATE complimentary_grants SET status = 'revoked', revoked_at = {}, revoked_by = $2, revoked_reason = $3 WHERE id = $4::uuid",
        ts_sql(1)
    ))
    .bind(n)
    .bind(&revoked_by)
    .bind(&reason)
    .bind(&existing.id)
    .execute(tx.conn())
    .await?;
    sqlx::query(&format!(
        "UPDATE organization_subscriptions SET current_period_end = LEAST(current_period_end, {}), updated_at = now() \
         WHERE org_id = $2::uuid AND complimentary_grant_id = $3::uuid",
        ts_sql(1)
    ))
    .bind(n)
    .bind(&oid)
    .bind(&existing.id)
    .execute(tx.conn())
    .await?;
    let tr = aeiv::recompute(state, tx, &oid, "complimentary_revoke", None).await?;
    let meta = json!({"revokedBy": revoked_by, "reason": reason, "statusBefore": tr.old, "statusAfter": tr.new});
    write_audit(
        tx,
        &oid,
        None,
        "billing.complimentary_revoked",
        Some(&existing.id),
        Some(&meta),
    )
    .await?;
    grant_by_id(tx, &existing.id).await
}

// ── the CLI (`jobs/grant_complimentary.py`) ──────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub enum Cli {
    Grant {
        org_id: String,
        expect_org_name: String,
        seats: i64,
        plan: String,
        years: i64,
        reason: String,
        dry_run: bool,
        authority: Option<String>,
    },
    Revoke {
        org_id: String,
        reason: String,
        dry_run: bool,
        authority: Option<String>,
    },
    Show {
        org_id: String,
    },
}

pub const USAGE: &str = "usage: grant-complimentary {grant,revoke,show} --org-id <uuid> ...\n  \
    grant  --org-id ID --expect-org-name NAME --seats N [--plan monthly|annual] [--years N] --reason TEXT [--dry-run] [--authority TEXT]\n  \
    revoke --org-id ID --reason TEXT [--dry-run] [--authority TEXT]\n  \
    show   --org-id ID";

/// argparse-style parsing (`--opt value` or `--opt=value`); any error is exit code 2 with the message on stderr.
pub fn parse_cli(args: &[String]) -> Result<Cli, String> {
    let Some(cmd) = args.first() else {
        return Err("the following arguments are required: cmd".to_owned());
    };
    let allowed: &[&str] = match cmd.as_str() {
        "grant" => &[
            "--org-id",
            "--expect-org-name",
            "--seats",
            "--plan",
            "--years",
            "--reason",
            "--authority",
        ],
        "revoke" => &["--org-id", "--reason", "--authority"],
        "show" => &["--org-id"],
        other => {
            return Err(format!(
                "argument cmd: invalid choice: {} (choose from 'grant', 'revoke', 'show')",
                bliss_authz::py_repr(&json!(other))
            ));
        }
    };
    let mut values: std::collections::BTreeMap<String, String> = Default::default();
    let mut dry_run = false;
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_owned(), Some(v.to_owned())),
            _ => (a.clone(), None),
        };
        if name == "--dry-run" && matches!(cmd.as_str(), "grant" | "revoke") && inline.is_none() {
            dry_run = true;
            i += 1;
            continue;
        }
        if !allowed.contains(&name.as_str()) {
            return Err(format!("unrecognized arguments: {a}"));
        }
        let value = match inline {
            Some(v) => v,
            None => {
                i += 1;
                args.get(i)
                    .cloned()
                    .ok_or_else(|| format!("argument {name}: expected one argument"))?
            }
        };
        values.insert(name, value);
        i += 1;
    }
    let req = |k: &str| {
        values
            .get(k)
            .cloned()
            .ok_or_else(|| format!("the following arguments are required: {k}"))
    };
    let int = |k: &str, default: Option<i64>| -> Result<i64, String> {
        match values.get(k) {
            Some(v) => v.trim().parse::<i64>().map_err(|_| {
                format!(
                    "argument {k}: invalid int value: {}",
                    bliss_authz::py_repr(&json!(v))
                )
            }),
            None => default.ok_or_else(|| format!("the following arguments are required: {k}")),
        }
    };
    Ok(match cmd.as_str() {
        "grant" => {
            let plan = values
                .get("--plan")
                .cloned()
                .unwrap_or_else(|| "annual".to_owned());
            if !PLANS.contains(&plan.as_str()) {
                return Err(format!(
                    "argument --plan: invalid choice: {} (choose from 'monthly', 'annual')",
                    bliss_authz::py_repr(&json!(plan))
                ));
            }
            Cli::Grant {
                org_id: req("--org-id")?,
                expect_org_name: req("--expect-org-name")?,
                seats: int("--seats", None)?,
                plan,
                years: int("--years", Some(1))?,
                reason: req("--reason")?,
                dry_run,
                authority: values.get("--authority").cloned(),
            }
        }
        "revoke" => Cli::Revoke {
            org_id: req("--org-id")?,
            reason: req("--reason")?,
            dry_run,
            authority: values.get("--authority").cloned(),
        },
        _ => Cli::Show {
            org_id: req("--org-id")?,
        },
    })
}

/// `getpass.getuser()`: `LOGNAME`, `USER`, `LNAME`, `USERNAME`, else the passwd entry of the process uid.
fn host_user() -> String {
    for k in ["LOGNAME", "USER", "LNAME", "USERNAME"] {
        if let Ok(v) = std::env::var(k)
            && !v.is_empty()
        {
            return v;
        }
    }
    let uid = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("Uid:"))
                .and_then(|r| r.split_whitespace().next().map(str::to_owned))
        });
    if let Some(uid) = uid
        && let Ok(passwd) = std::fs::read_to_string("/etc/passwd")
        && let Some(name) = passwd.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.get(2) == Some(&uid.as_str())).then(|| f[0].to_owned())
        })
    {
        return name;
    }
    "unknown".to_owned()
}

/// `_operator`: the host user running the command, plus (when given) the human authority that approved it.
pub fn operator(user: &str, authority: Option<&str>) -> String {
    let who = format!("platform-owner-cli:{user}");
    match authority.map(str::trim).filter(|a| !a.is_empty()) {
        Some(a) => format!("{who}; authority: {a}"),
        None => who,
    }
}

async fn show(state: &AppState, org_id: &str) -> Result<Value, Error> {
    let oid = dbx::s(dbx::parse_uuid(org_id)?);
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let policy = Policy::from_settings(&state.settings);
    let e = billing::get_entitlement(&mut tx, &oid, &policy).await?;
    let period_end: Option<String> = sqlx::query_scalar(&format!(
        "SELECT {} FROM organization_subscriptions WHERE org_id = $1::uuid",
        dbx::isoformat("current_period_end")
    ))
    .bind(&oid)
    .fetch_optional(tx.conn())
    .await?
    .flatten();
    let rows = sqlx::query(&format!(
        "{} WHERE org_id = $1::uuid ORDER BY created_at",
        grant_select()
    ))
    .bind(&oid)
    .fetch_all(tx.conn())
    .await?;
    tx.commit().await.map_err(ApiErr::from)?;
    let grants: Vec<Value> = rows
        .iter()
        .map(|r| grant_from_row(r).map(|g| Value::Object(g.view())))
        .collect::<Result<_, _>>()?;
    Ok(
        json!({"orgId": org_id, "subscriptionType": e.subscription_type(), "status": e.status.as_str(), "access": e.access,
              "memberLimit": e.member_limit, "activeMembers": e.active_members, "availableSeats": e.available_seats(),
              "periodEnd": period_end, "grants": grants}),
    )
}

async fn mutate(state: &AppState, cli: &Cli) -> Result<Value, Error> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let outcome: Result<(Value, bool), Error> = async {
        match cli {
            Cli::Grant {
                org_id,
                expect_org_name,
                seats,
                plan,
                years,
                reason,
                authority,
                dry_run,
            } => {
                let by = operator(&host_user(), authority.as_deref());
                let (g, created) = grant(
                    state,
                    &mut tx,
                    &GrantRequest {
                        org_id,
                        seats: *seats,
                        granted_by: &by,
                        reason,
                        plan_type: plan,
                        years: *years,
                        expect_org_name: Some(expect_org_name),
                    },
                )
                .await?;
                let mut out = Map::new();
                out.insert("created".to_owned(), json!(created));
                out.extend(g.view());
                Ok((Value::Object(out), *dry_run))
            }
            Cli::Revoke {
                org_id,
                reason,
                authority,
                dry_run,
            } => {
                let by = operator(&host_user(), authority.as_deref());
                let g = revoke(state, &mut tx, org_id, &by, reason).await?;
                let mut out = Map::new();
                out.insert("revoked".to_owned(), json!(true));
                out.extend(g.view());
                Ok((Value::Object(out), *dry_run))
            }
            Cli::Show { .. } => Err(Error::Refused("show has no transaction".to_owned())),
        }
    }
    .await;
    match outcome {
        Ok((mut out, dry_run)) => {
            if dry_run {
                // Everything above ran; nothing is committed.
                tx.rollback().await.map_err(ApiErr::from)?;
                out["dryRun"] = json!(true);
            } else {
                tx.commit().await.map_err(ApiErr::from)?;
            }
            Ok(out)
        }
        Err(e) => {
            let _ = tx.rollback().await;
            Err(e)
        }
    }
}

/// Run one parsed command; returns the process exit code (0 ok, 2 refused). The JSON block goes to stdout, `refused: ...` to stderr.
pub async fn run_cli(state: &AppState, cli: &Cli) -> i32 {
    let result = match cli {
        Cli::Show { org_id } => show(state, org_id).await,
        _ => mutate(state, cli).await,
    };
    match result {
        Ok(out) => {
            println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
            0
        }
        Err(Error::Refused(m)) => {
            eprintln!("refused: {m}");
            2
        }
        Err(Error::Api(e)) => {
            eprintln!("grant-complimentary: {}", e.message);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn terms_are_validated_with_the_legacy_messages() {
        assert!(validate_terms("annual", 10, 1, "Owner-authorized.").is_ok());
        assert!(validate_terms("monthly", 1, 10, "r").is_ok());
        assert!(validate_terms("annual", MAX_SEATS, 1, "r").is_ok());
        assert_eq!(
            validate_terms("lifetime", 10, 1, "r").unwrap_err(),
            "plan must be one of ('monthly', 'annual')"
        );
        assert_eq!(
            validate_terms("annual", 0, 1, "r").unwrap_err(),
            "seats must be between 1 and 10000"
        );
        assert!(validate_terms("annual", 10_001, 1, "r").is_err());
        assert_eq!(
            validate_terms("annual", 10, 0, "r").unwrap_err(),
            "years must be between 1 and 10"
        );
        assert!(validate_terms("annual", 10, 11, "r").is_err());
        assert_eq!(
            validate_terms("annual", 10, 1, "   ").unwrap_err(),
            "a reason is required for the audit trail"
        );
        // The test matrix of the legacy suite matches these substrings: "seats", "plan", "years".
    }

    #[test]
    fn the_org_name_check_is_case_and_space_insensitive() {
        assert_eq!(
            casefold("  RNR GRC Dev team "),
            casefold("rnr grc dev TEAM")
        );
        assert_ne!(
            casefold("RNR Consulting Pvt Ltd"),
            casefold("RNR GRC Dev team")
        );
        assert_eq!(casefold("Stra\u{df}e"), casefold("STRASSE"));
    }

    #[test]
    fn the_grant_end_date_is_exactly_one_year_after_activation() {
        // The production scenario: granted 2026-11-23 09:00 UTC for one year.
        let n = clock::micros_from_civil(2026, 11, 23, 9, 0, 0, 0);
        let g = Grant {
            id: "g".into(),
            org_id: "o".into(),
            plan_type: "annual".into(),
            seats: 10,
            status: "active".into(),
            activated_at_us: n,
            expires_at_us: clock::add_years_micros(n, 1),
            reason: REASON.into(),
            granted_by: "platform-owner-cli:test".into(),
        };
        let v = g.view();
        assert_eq!(v["activatedAt"], "2026-11-23T09:00:00+00:00");
        assert_eq!(v["expiresAt"], "2027-11-23T09:00:00+00:00");
        assert_eq!(
            v.keys().cloned().collect::<Vec<_>>(),
            [
                "grantId",
                "orgId",
                "product",
                "plan",
                "subscriptionType",
                "status",
                "seats",
                "paymentAmountMinor",
                "paymentStatus",
                "autoRenew",
                "activatedAt",
                "expiresAt",
                "grantedBy",
                "reason"
            ]
        );
        assert_eq!(v["subscriptionType"], "COMPLIMENTARY");
        assert_eq!(
            (
                v["paymentAmountMinor"].clone(),
                v["paymentStatus"].clone(),
                v["autoRenew"].clone()
            ),
            (json!(0), json!("NOT_REQUIRED"), json!(false))
        );
    }

    const REASON: &str = "Owner-authorized complimentary annual subscription.";

    #[test]
    fn the_operator_record_names_the_host_user_and_the_authority() {
        assert_eq!(operator("alice", None), "platform-owner-cli:alice");
        assert_eq!(operator("alice", Some("  ")), "platform-owner-cli:alice");
        assert_eq!(
            operator("alice", Some(" BlissWork repository owner ")),
            "platform-owner-cli:alice; authority: BlissWork repository owner"
        );
    }

    #[test]
    fn the_cli_parses_the_documented_invocations() {
        let cli = parse_cli(&a(&[
            "grant",
            "--org-id",
            "o1",
            "--expect-org-name",
            "RNR GRC Dev team",
            "--seats",
            "10",
            "--plan",
            "annual",
            "--years",
            "1",
            "--authority",
            "BlissWork repository owner",
            "--reason",
            REASON,
            "--dry-run",
        ]))
        .expect("grant");
        assert_eq!(
            cli,
            Cli::Grant {
                org_id: "o1".into(),
                expect_org_name: "RNR GRC Dev team".into(),
                seats: 10,
                plan: "annual".into(),
                years: 1,
                reason: REASON.into(),
                dry_run: true,
                authority: Some("BlissWork repository owner".into()),
            }
        );
        // Defaults: plan annual, years 1, no dry run.
        let Cli::Grant {
            plan,
            years,
            dry_run,
            ..
        } = parse_cli(&a(&[
            "grant",
            "--org-id=o1",
            "--expect-org-name=N",
            "--seats=3",
            "--reason=r",
        ]))
        .expect("defaults")
        else {
            panic!("grant")
        };
        assert_eq!((plan.as_str(), years, dry_run), ("annual", 1, false));
        assert_eq!(
            parse_cli(&a(&["revoke", "--org-id", "o1", "--reason", "why"])).expect("revoke"),
            Cli::Revoke {
                org_id: "o1".into(),
                reason: "why".into(),
                dry_run: false,
                authority: None
            }
        );
        assert_eq!(
            parse_cli(&a(&["show", "--org-id", "o1"])).expect("show"),
            Cli::Show {
                org_id: "o1".into()
            }
        );
    }

    #[test]
    fn the_cli_refuses_what_argparse_refuses() {
        for bad in [
            a(&[]),
            a(&["bogus"]),
            a(&["grant", "--org-id", "o1"]),
            a(&[
                "grant",
                "--org-id",
                "o1",
                "--expect-org-name",
                "N",
                "--seats",
                "ten",
                "--reason",
                "r",
            ]),
            a(&[
                "grant",
                "--org-id",
                "o1",
                "--expect-org-name",
                "N",
                "--seats",
                "1",
                "--reason",
                "r",
                "--plan",
                "lifetime",
            ]),
            a(&[
                "grant",
                "--org-id",
                "o1",
                "--expect-org-name",
                "N",
                "--seats",
                "1",
                "--reason",
                "r",
                "--bogus",
                "x",
            ]),
            a(&["revoke", "--org-id", "o1"]),
            a(&["revoke", "--org-id", "o1", "--reason"]),
            a(&["show", "--org-id", "o1", "--dry-run"]),
            a(&["show", "--org-id", "o1", "--reason", "x"]),
            a(&["revoke", "--org-id", "o1", "--reason", "r", "--seats", "3"]),
        ] {
            assert!(parse_cli(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn sql_fragments_bind_exact_microsecond_instants() {
        assert!(micros_sql("x").contains("extract(microseconds FROM x)"));
        assert_eq!(
            ts_sql(6),
            "(TIMESTAMPTZ 'epoch' + $6::bigint * interval '1 microsecond')"
        );
        assert!(grant_select().contains("FROM complimentary_grants"));
    }
}
