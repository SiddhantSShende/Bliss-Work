//! Owner-authorized complimentary subscriptions against a real Postgres, through the real entitlement resolver, the real state
//! machine and the real RLS role (port of `tests/integration/test_complimentary.py`).
//!
//! The Rust service reads the DATABASE clock (the Python tests injected `now`), so "time passing" is simulated by shifting every
//! stored instant of the org back by the same interval ([`advance`]); the resolver then sees exactly what it would see later.

use auth_svc::billing::{self, Policy, Status};
use auth_svc::complimentary::{self, Cli, Error as CErr, GrantRequest};
use auth_svc::{aeiv, audit, dbx};
use serde_json::Value;
use uuid::Uuid;

use crate::common::{DAY, Env};

const REASON: &str = "Owner-authorized complimentary annual subscription.";
const NAME: &str = "RNR GRC Dev team";

/// Shift every stored instant of `org` back by `secs` (= the clock moved forward by `secs`).
pub async fn advance(env: &Env, org: Uuid, secs: i64) {
    env.exec(&format!(
        "UPDATE complimentary_grants SET activated_at = activated_at - interval '{secs} seconds', \
           expires_at = expires_at - interval '{secs} seconds', revoked_at = revoked_at - interval '{secs} seconds' WHERE org_id = '{org}';\
         UPDATE organization_subscriptions SET trial_started_at = trial_started_at - interval '{secs} seconds', \
           trial_ends_at = trial_ends_at - interval '{secs} seconds', current_period_start = current_period_start - interval '{secs} seconds', \
           current_period_end = current_period_end - interval '{secs} seconds', next_billing_date = next_billing_date - interval '{secs} seconds', \
           grace_ends_at = grace_ends_at - interval '{secs} seconds', suspend_at = suspend_at - interval '{secs} seconds', \
           delete_at = delete_at - interval '{secs} seconds' WHERE org_id = '{org}'"
    ))
    .await;
}

pub async fn grant(env: &Env, org: Uuid, seats: i64) -> Result<(complimentary::Grant, bool), CErr> {
    grant_with(env, org, seats, "annual", 1, None).await
}

pub async fn grant_with(
    env: &Env,
    org: Uuid,
    seats: i64,
    plan: &str,
    years: i64,
    expect: Option<&str>,
) -> Result<(complimentary::Grant, bool), CErr> {
    let mut tx = dbx::begin_bypass(&env.state.db).await.map_err(CErr::Api)?;
    let org_s = org.to_string();
    let out = complimentary::grant(
        &env.state,
        &mut tx,
        &GrantRequest {
            org_id: &org_s,
            seats,
            granted_by: "platform-owner-cli:test",
            reason: REASON,
            plan_type: plan,
            years,
            expect_org_name: expect,
        },
    )
    .await;
    match out {
        Ok(v) => {
            tx.commit().await.unwrap();
            Ok(v)
        }
        Err(e) => {
            tx.rollback().await.unwrap();
            Err(e)
        }
    }
}

pub async fn ent(env: &Env, org: Uuid) -> billing::Entitlement {
    let mut tx = dbx::begin_org(&env.state.db, org).await.unwrap();
    let e = billing::get_entitlement(
        &mut tx,
        &org.to_string(),
        &Policy::from_settings(&env.state.settings),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    e
}

async fn reserve(env: &Env, org: Uuid) -> Result<(), auth_svc::error::ApiErr> {
    let mut tx = dbx::begin_org(&env.state.db, org).await.unwrap();
    let r = billing::reserve_seat(
        &mut tx,
        &org.to_string(),
        &Policy::from_settings(&env.state.settings),
        1,
        None,
    )
    .await;
    tx.commit().await.unwrap();
    r
}

fn refused(e: CErr) -> String {
    match e {
        CErr::Refused(m) => m,
        CErr::Api(a) => panic!("expected a refusal, got an internal failure: {}", a.message),
    }
}

async fn db_status(env: &Env, org: Uuid) -> String {
    env.scalar_str(&format!(
        "SELECT subscription_status FROM organization_subscriptions WHERE org_id = '{org}'"
    ))
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn grant_makes_the_org_active_complimentary_with_exactly_ten_seats() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    let before = ent(&env, org).await;
    assert_eq!(before.status, Status::TrialExpired);
    assert_eq!((before.member_limit, before.available_seats()), (9, 1));

    let (g, created) = grant(&env, org, 10).await.unwrap();
    let e = ent(&env, org).await;
    assert!(created && g.status == "active");
    assert_eq!(
        (e.status, e.access, e.subscription_type()),
        (Status::Active, true, "COMPLIMENTARY")
    );
    // 10 in total, NOT 9 + 10
    assert_eq!(
        (e.member_limit, e.active_members, e.available_seats()),
        (10, 8, 2)
    );
    assert_eq!(e.plan_type.as_deref(), Some("annual"));
    assert!(!e.cancel_at_period_end && e.next_billing_date.is_none());
    // exactly one year, to the microsecond
    let span = env
        .scalar_i64(&format!(
            "SELECT (expires_at = activated_at + interval '1 year')::int FROM complimentary_grants WHERE id = '{}'",
            g.id
        ))
        .await;
    assert_eq!(span, 1);
    assert_eq!(
        g.expires_at_us,
        auth_svc::clock::add_years_micros(g.activated_at_us, 1)
    );
    let end_us = (e.current_period_end.unwrap() * 1e6).round() as i64;
    assert!(
        (end_us - g.expires_at_us).abs() < 2,
        "period end == grant expiry"
    );

    let row = sqlx::query_as::<_, (String, String, String, i32, String, bool, String, i32, String)>(
        "SELECT product, subscription_type, plan_type, payment_amount_minor, payment_status, auto_renew, billing_provider, seats, granted_by \
         FROM complimentary_grants WHERE id = $1::uuid",
    )
    .bind(&g.id)
    .fetch_one(&env.admin)
    .await
    .unwrap();
    assert_eq!(
        (
            row.0.as_str(),
            row.1.as_str(),
            row.2.as_str(),
            row.3,
            row.4.as_str(),
            row.5,
            row.6.as_str(),
            row.7
        ),
        (
            "blisswork",
            "COMPLIMENTARY",
            "annual",
            0,
            "NOT_REQUIRED",
            false,
            "AEIV Global",
            10
        )
    );
    assert!(row.8.starts_with("platform-owner-cli:"));
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn existing_members_keep_access_two_more_join_and_the_eleventh_is_rejected() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    grant(&env, org, 10).await.unwrap();
    reserve(&env, org).await.unwrap(); // 9th
    env.seed_bare_user(org).await;
    reserve(&env, org).await.unwrap(); // 10th
    env.seed_bare_user(org).await;
    let err = reserve(&env, org).await.unwrap_err(); // 11th
    assert_eq!(err.status, 402);
    assert!(err.message.contains("10"), "{}", err.message);
    let e = ent(&env, org).await;
    assert_eq!(
        (e.active_members, e.available_seats(), e.access),
        (10, 0, true)
    );
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM users WHERE org_id = '{org}' AND status = 'active'"
        ))
        .await,
        10,
        "nobody was removed or locked out"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_expired_free_trial_cannot_deactivate_the_annual_subscription() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    grant(&env, org, 10).await.unwrap();
    let mut shifted = 0;
    for days in [1, 5, 30, 200, 364] {
        advance(&env, org, (days - shifted) * DAY).await;
        shifted = days;
        let e = ent(&env, org).await;
        assert_eq!((e.status, e.access), (Status::Active, true), "day {days}");
    }
    // a lifecycle tick long after the trial's own suspension/deletion dates changes nothing
    aeiv::tick(&env.state, 500).await.unwrap();
    assert_eq!(db_status(&env, org).await, "ACTIVE");
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM organization_deletion_jobs WHERE org_id = '{org}'"
        ))
        .await,
        0
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn it_never_renews_and_expiry_is_enforced() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    grant(&env, org, 10).await.unwrap();
    advance(&env, org, 362 * DAY).await;
    let near = ent(&env, org).await;
    assert_eq!(
        (near.status, near.subscription_type()),
        (Status::Active, "COMPLIMENTARY")
    ); // no RENEWAL_DUE nag
    advance(&env, org, 4 * DAY).await; // day 366
    let ended = ent(&env, org).await;
    assert_eq!((ended.status, ended.access), (Status::Cancelled, true)); // 48 h recovery window
    advance(&env, org, 2 * DAY).await; // day 368
    let gone = ent(&env, org).await;
    assert_eq!((gone.status, gone.access), (Status::Suspended, false));
    let err = reserve(&env, org).await.unwrap_err();
    assert_eq!(err.status, 403);
    let nb: Option<String> = env
        .scalar_str(&format!(
            "SELECT next_billing_date::text FROM organization_subscriptions WHERE org_id = '{org}'"
        ))
        .await;
    assert!(nb.is_none(), "nothing scheduled to charge");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn state_survives_a_restart_and_the_scheduler_never_asks_aeiv() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    grant(&env, org, 10).await.unwrap();
    advance(&env, org, 100 * DAY).await;
    // a fresh process = a fresh pool, same database
    let mut cfg = bliss_db::DbConfig::new(
        "auth-svc-test-restart",
        env.state.settings.auth_database_url.clone(),
    );
    cfg.privileged_role = bliss_db::config::PrivilegedRolePolicy::Refuse;
    let fresh = bliss_db::Db::connect(&cfg).await.unwrap();
    let mut tx = dbx::begin_org(&fresh, org).await.unwrap();
    let e = billing::get_entitlement(
        &mut tx,
        &org.to_string(),
        &Policy::from_settings(&env.state.settings),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        (e.status, e.member_limit, e.subscription_type()),
        (Status::Active, 10, "COMPLIMENTARY")
    );
    fresh.close().await;
    // the grant ends; the tick moves it into suspension WITHOUT a snapshot pull (AEIV credentials ARE configured here)
    assert!(aeiv::is_configured(&env.state));
    advance(&env, org, 266 * DAY).await; // day 366
    aeiv::tick(&env.state, 500).await.unwrap();
    advance(&env, org, 2 * DAY).await; // day 368
    aeiv::tick(&env.state, 500).await.unwrap();
    assert_eq!(db_status(&env, org).await, "SUSPENDED");
    assert!(
        env.aeiv.pull_calls().is_empty(),
        "{:?}",
        env.aeiv.pull_calls()
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn repeating_the_grant_is_a_noop_not_a_second_subscription() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    let (g1, c1) = grant(&env, org, 10).await.unwrap();
    let transitions = env
        .scalar_i64(&format!(
            "SELECT count(*) FROM subscription_transitions WHERE org_id = '{org}'"
        ))
        .await;
    let (g2, c2) = grant(&env, org, 10).await.unwrap();
    assert_eq!((c1, c2), (true, false));
    assert_eq!((g1.id.clone(), g1.expires_at_us), (g2.id, g2.expires_at_us));
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM complimentary_grants WHERE org_id = '{org}'"
        ))
        .await,
        1
    );
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM subscription_transitions WHERE org_id = '{org}'"
        ))
        .await,
        transitions
    );
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM audit_log WHERE org_id = '{org}' AND action = 'billing.complimentary_granted'"
        ))
        .await,
        1
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn concurrent_grant_requests_create_exactly_one_subscription() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    let (a, b, c, d, e, f) = tokio::join!(
        grant(&env, org, 10),
        grant(&env, org, 10),
        grant(&env, org, 10),
        grant(&env, org, 10),
        grant(&env, org, 10),
        grant(&env, org, 10)
    );
    let results = vec![a, b, c, d, e, f];
    let created = results
        .iter()
        .filter(|r| matches!(r, Ok((_, true))))
        .count();
    let others = results
        .iter()
        .filter(|r| matches!(r, Ok((_, false))))
        .count();
    assert_eq!(
        (created, others),
        (1, 5),
        "{:?}",
        results
            .iter()
            .map(|r| r.as_ref().map(|(_, c)| *c).map_err(|_| ()))
            .collect::<Vec<_>>()
    );
    let ids: std::collections::HashSet<String> = results
        .iter()
        .map(|r| r.as_ref().unwrap().0.id.clone())
        .collect();
    assert_eq!(ids.len(), 1);
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM complimentary_grants WHERE org_id = '{org}' AND status = 'active'"
        ))
        .await,
        1
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_different_request_is_refused_not_silently_applied() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    grant(&env, org, 10).await.unwrap();
    let m = refused(grant(&env, org, 25).await.unwrap_err());
    assert!(m.contains("revoke it first"), "{m}");
    assert_eq!(ent(&env, org).await.member_limit, 10);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn bad_requests_are_refused_and_change_nothing() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    for (seats, plan, years, expect, needle) in [
        (10, "annual", 1, Some("Some Other Org"), "name mismatch"),
        (0, "annual", 1, None, "seats"),
        (10, "lifetime", 1, None, "plan"),
        (10, "annual", 0, None, "years"),
    ] {
        let m = refused(
            grant_with(&env, org, seats, plan, years, expect)
                .await
                .unwrap_err(),
        );
        assert!(m.contains(needle), "{needle}: {m}");
        assert_eq!(ent(&env, org).await.subscription_type(), "TRIAL");
        assert_eq!(
            env.scalar_i64(&format!(
                "SELECT count(*) FROM complimentary_grants WHERE org_id = '{org}'"
            ))
            .await,
            0
        );
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn name_check_is_case_insensitive_and_the_grant_lands_on_that_org_only() {
    let env = Env::new().await;
    let target = env.seed_org(NAME, 8, true).await;
    let other = env.seed_org("RNR Consulting Pvt Ltd", 8, true).await;
    grant_with(&env, target, 10, "annual", 1, Some("rnr grc dev TEAM"))
        .await
        .unwrap();
    assert_eq!(ent(&env, target).await.subscription_type(), "COMPLIMENTARY");
    let o = ent(&env, other).await;
    assert_eq!((o.subscription_type(), o.member_limit), ("TRIAL", 9));
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn unknown_orgs_and_orgs_with_an_aeiv_subscription_are_refused() {
    let env = Env::new().await;
    let m = refused(grant(&env, Uuid::new_v4(), 10).await.unwrap_err());
    assert!(m.contains("not found"), "{m}");
    let paid = env.seed_org(NAME, 8, true).await;
    env.exec(&format!("UPDATE organization_subscriptions SET aeiv_subscription_id = 'sub_X' WHERE org_id = '{paid}'")).await;
    let m = refused(grant(&env, paid, 10).await.unwrap_err());
    assert!(m.contains("AEIV subscription on record"), "{m}");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_database_itself_refuses_a_grant_with_a_price_or_auto_renewal() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    for (col, val) in [
        ("payment_amount_minor", "100"),
        ("payment_status", "'PAID'"),
        ("auto_renew", "true"),
    ] {
        // as the SERVICE role (constraints bind it too)
        let mut tx = dbx::begin_bypass(&env.state.db).await.unwrap();
        let r = sqlx::query(&format!(
            "INSERT INTO complimentary_grants (id, org_id, plan_type, seats, activated_at, expires_at, granted_by, reason, {col}) \
             VALUES ($1, $2, 'annual', 10, now(), now() + interval '1 year', 't', 'r', {val})"
        ))
        .bind(Uuid::new_v4())
        .bind(org)
        .execute(tx.conn())
        .await;
        assert!(r.is_err(), "{col} must violate a CHECK constraint");
        assert_eq!(
            auth_svc::dbx::unique_violation_constraint(&r.unwrap_err()),
            None
        );
        tx.rollback().await.unwrap();
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn row_level_security_hides_another_orgs_grant() {
    let env = Env::new().await;
    let a = env.seed_org("Org A", 1, true).await;
    let b = env.seed_org("Org B", 1, true).await;
    let (ga, _) = grant_with(&env, a, 3, "annual", 1, None).await.unwrap();
    let (gb, _) = grant_with(&env, b, 4, "annual", 1, None).await.unwrap();
    let mut tx = dbx::begin_org(&env.state.db, a).await.unwrap(); // org context WITHOUT bypass
    let seen: Vec<String> = sqlx::query_scalar("SELECT id::text FROM complimentary_grants")
        .fetch_all(tx.conn())
        .await
        .unwrap();
    let subs: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_subscriptions")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(seen, vec![ga.id]);
    assert!(!seen.contains(&gb.id));
    assert_eq!(subs, 1);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_grant_is_recorded_in_the_tamper_evident_audit_log() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    let (g, _) = grant(&env, org, 10).await.unwrap();
    let (target, meta): (Option<String>, Value) = sqlx::query_as(
        "SELECT target, meta FROM audit_log WHERE org_id = $1 AND action = 'billing.complimentary_granted'",
    )
    .bind(org)
    .fetch_one(&env.admin)
    .await
    .unwrap();
    assert_eq!(target.as_deref(), Some(g.id.as_str()));
    assert_eq!(meta["seats"], 10);
    assert_eq!(meta["paymentAmountMinor"], 0);
    assert_eq!(meta["paymentStatus"], "NOT_REQUIRED");
    assert_eq!(meta["reason"], REASON);
    assert_eq!(meta["autoRenew"], false);
    let year = (auth_svc::clock::iso_from_micros(g.expires_at_us))
        .chars()
        .take(4)
        .collect::<String>();
    assert!(meta["expiresAt"].as_str().unwrap().starts_with(&year));
    let mut tx = dbx::begin_org(&env.state.db, org).await.unwrap();
    let report = audit::verify_audit_chain(&mut tx, &org.to_string())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(report.ok, "{:?}", report);
    let tr: Vec<(Option<String>, String, String)> = sqlx::query_as(
        "SELECT from_status, to_status, trigger FROM subscription_transitions WHERE org_id = $1",
    )
    .bind(org)
    .fetch_all(&env.admin)
    .await
    .unwrap();
    assert_eq!(
        tr,
        vec![(
            Some("TRIAL_ACTIVE".into()),
            "ACTIVE".into(),
            "complimentary_grant".into()
        )]
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn granting_makes_no_aeiv_call_and_records_no_payment_artifacts() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    grant(&env, org, 10).await.unwrap();
    assert!(env.aeiv.pull_calls().is_empty());
    for t in ["billing_events", "billing_handover_tokens"] {
        assert_eq!(
            env.scalar_i64(&format!("SELECT count(*) FROM {t} WHERE org_id = '{org}'"))
                .await,
            0,
            "{t}"
        );
    }
    let row: (Option<String>, Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT aeiv_customer_id, aeiv_subscription_id, last_payment_reference, aeiv_status FROM organization_subscriptions WHERE org_id = $1",
    )
    .bind(org)
    .fetch_one(&env.admin)
    .await
    .unwrap();
    assert_eq!(row, (None, None, None, None), "nothing fabricated");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn revoke_ends_it_now_keeps_everyone_and_allows_a_fresh_grant() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    let (g, _) = grant(&env, org, 10).await.unwrap();
    advance(&env, org, 10 * DAY).await;
    {
        let mut tx = dbx::begin_bypass(&env.state.db).await.unwrap();
        let r = complimentary::revoke(
            &env.state,
            &mut tx,
            &org.to_string(),
            "platform-owner-cli:test",
            "test",
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(r.status, "revoked");
    }
    let e = ent(&env, org).await;
    assert_eq!(
        (e.status, e.access, e.active_members, e.member_limit),
        (Status::Cancelled, true, 8, 10)
    );
    advance(&env, org, 3 * DAY).await;
    assert_eq!(ent(&env, org).await.status, Status::Suspended);
    let (g2, created) = grant(&env, org, 10).await.unwrap();
    assert!(created && g2.id != g.id);
    assert_eq!(ent(&env, org).await.status, Status::Active);
    let states: Vec<String> = sqlx::query_scalar(
        "SELECT status FROM complimentary_grants WHERE org_id = $1 ORDER BY status",
    )
    .bind(org)
    .fetch_all(&env.admin)
    .await
    .unwrap();
    assert_eq!(states, vec!["active", "revoked"]);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_expired_grant_can_be_replaced() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    let (g1, _) = grant(&env, org, 10).await.unwrap();
    advance(&env, org, 366 * DAY).await;
    let (g2, created) = grant(&env, org, 10).await.unwrap();
    assert!(created && g2.id != g1.id);
    let states: Vec<String> = sqlx::query_scalar(
        "SELECT status FROM complimentary_grants WHERE org_id = $1 ORDER BY status",
    )
    .bind(org)
    .fetch_all(&env.admin)
    .await
    .unwrap();
    assert_eq!(states, vec!["active", "expired"]);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_operator_cli_dry_run_changes_nothing_and_exit_codes_match() {
    let env = Env::new().await;
    let org = env.seed_org(NAME, 8, true).await;
    let mk = |dry_run: bool, name: &str| Cli::Grant {
        org_id: org.to_string(),
        expect_org_name: name.to_owned(),
        seats: 10,
        plan: "annual".into(),
        years: 1,
        reason: REASON.into(),
        dry_run,
        authority: Some("BlissWork repository owner".into()),
    };
    assert_eq!(complimentary::run_cli(&env.state, &mk(true, NAME)).await, 0);
    assert_eq!(
        ent(&env, org).await.subscription_type(),
        "TRIAL",
        "dry run rolls back"
    );
    assert_eq!(
        complimentary::run_cli(&env.state, &mk(false, NAME)).await,
        0
    );
    assert_eq!(
        complimentary::run_cli(&env.state, &mk(false, NAME)).await,
        0,
        "idempotent"
    );
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM complimentary_grants WHERE org_id = '{org}'"
        ))
        .await,
        1
    );
    let by = env
        .scalar_str(&format!(
            "SELECT granted_by FROM complimentary_grants WHERE org_id = '{org}'"
        ))
        .await
        .unwrap();
    assert!(
        by.starts_with("platform-owner-cli:")
            && by.contains("authority: BlissWork repository owner"),
        "{by}"
    );
    assert_eq!(
        complimentary::run_cli(&env.state, &mk(false, "Wrong Org")).await,
        2
    );
    assert_eq!(
        complimentary::run_cli(
            &env.state,
            &Cli::Show {
                org_id: org.to_string()
            }
        )
        .await,
        0
    );
}
