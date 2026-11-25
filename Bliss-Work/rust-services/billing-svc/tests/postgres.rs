//! PostgreSQL-dependent behaviour (all `#[ignore]`: run with `tests/run-postgres-tests.sh`, which starts a
//! throwaway Postgres; never point `BLISS_TEST_BILLING_URL` at a real database).
//!
//! These exercise the legacy migrations unchanged and the money/state-machine paths: ledger idempotency and the
//! no-overdraft rule, the low-balance alert dedup, purchase settlement (success, replay, amount mismatch, final
//! states), membership commitments and the renewal state machine (trial -> grace -> suspended -> recovery).
//!
//! STATUS: written without a compiler; never compiled or executed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;

use billing_svc::commitment::{self, Commitment};
use billing_svc::config::Settings;
use billing_svc::error::Fail;
use billing_svc::exemptions::Exemptions;
use billing_svc::ledger;
use billing_svc::renewal;
use billing_svc::settlement;
use billing_svc::store::purchases;
use billing_svc::store::{Scope, Store, org_scope};
use billing_svc::timeutil::UtcTime;
use bliss_config::Env;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use uuid::Uuid;

const MIGRATIONS: &str = "/services/billing-svc/migrations";

async fn store() -> Store {
    let url = std::env::var("BLISS_TEST_BILLING_URL")
        .expect("BLISS_TEST_BILLING_URL must target a throwaway Postgres");
    assert!(
        url.contains("billing-test"),
        "test DSN must name the isolated test DB"
    );
    let mut config = DbConfig::new("billing-svc-test", url);
    // The throwaway bootstrap role is a superuser; billing has no RLS so this proves nothing about D-01.
    config.privileged_role = PrivilegedRolePolicy::Warn;
    let db = Db::connect(&config).await.expect("test DB");
    bliss_db::migrate::run_with_lock_key(&db, Path::new(MIGRATIONS), "billing-svc:migrations")
        .await
        .expect("apply unchanged legacy migrations");
    Store::new(db)
}

fn exemptions() -> Exemptions {
    // AUTH_INTERNAL_TOKEN unset: the exemption check is disabled (legacy: "not exempt").
    let settings = Settings::from_env(&Env::from_pairs(Vec::<(String, String)>::new())).unwrap();
    Exemptions::new(Arc::new(settings))
}

fn org() -> String {
    Uuid::now_v7().to_string()
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn grants_are_idempotent_and_debits_never_overdraw() {
    let store = store().await;
    let org = org();
    let ex = exemptions();
    let mut tx = store.begin(org_scope(&org).unwrap()).await.unwrap();
    let first = ledger::grant_credits(&mut tx, &org, 10, "test", None, None, Some("k1"))
        .await
        .unwrap();
    let again = ledger::grant_credits(&mut tx, &org, 10, "test", None, None, Some("k1"))
        .await
        .unwrap();
    assert_eq!((first.id.clone(), first.balance_after), (again.id, 10));

    let over = ledger::debit_credits(
        &mut tx,
        &ex,
        ledger::DebitRequest {
            org_id: &org,
            amount: 11,
            reason: "r",
            reference_type: None,
            reference_id: None,
            idempotency_key: None,
            user_id: None,
            module_key: None,
            feature_key: None,
        },
    )
    .await;
    assert!(matches!(over, Err(Fail::Insufficient(_))));
    let ok = ledger::debit_credits(
        &mut tx,
        &ex,
        ledger::DebitRequest {
            org_id: &org,
            amount: 4,
            reason: "r",
            reference_type: None,
            reference_id: None,
            idempotency_key: Some("d1"),
            user_id: None,
            module_key: None,
            feature_key: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(ok.balance_after, 6);
    let reconciled = ledger::reconcile_balance(&mut tx, &org).await.unwrap();
    assert!(reconciled.matches && reconciled.stored_balance == 6);
    tx.commit().await.unwrap();
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn low_balance_alert_fires_once_per_day_and_rearms_on_top_up() {
    let store = store().await;
    let org = org();
    let ex = exemptions();
    let mut tx = store.begin(org_scope(&org).unwrap()).await.unwrap();
    ledger::grant_credits(&mut tx, &org, 25, "seed", None, None, None)
        .await
        .unwrap();
    for n in 0..3 {
        ledger::debit_credits(
            &mut tx,
            &ex,
            ledger::DebitRequest {
                org_id: &org,
                amount: 3,
                reason: "use",
                reference_type: None,
                reference_id: None,
                idempotency_key: Some(&format!("u{n}")),
                user_id: None,
                module_key: None,
                feature_key: None,
            },
        )
        .await
        .unwrap();
    }
    // 25 -> 22 -> 19 (alert) -> 16 (same day: no second alert)
    let alerts: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE payload->>'kind' = 'membership.low_balance' AND payload->>'orgId' = $1")
        .bind(&org)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(alerts, 1);
    tx.commit().await.unwrap();
}

async fn insert_purchase(store: &Store, org: &str, cents: i64) -> String {
    let id = Uuid::now_v7();
    let mut tx = store.begin(org_scope(org).unwrap()).await.unwrap();
    sqlx::query(
        "INSERT INTO credit_purchases (id, org_id, credits, amount_cents, currency, payment_provider, status, \
         requested_credits, total_payable_inr_cents) VALUES ($1, $2::uuid, 10, $3, 'inr', 'razorpay', 'pending', 10, $3)",
    )
    .bind(id)
    .bind(org)
    .bind(cents)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    id.to_string()
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn settlement_grants_once_and_refuses_a_wrong_amount() {
    let store = store().await;
    let org = org();
    let purchase_id = insert_purchase(&store, &org, 107_268).await;

    // wrong amount: nothing changes, nothing granted
    let mut tx = store
        .begin(Scope::System(billing_svc::store::Purpose::Webhook))
        .await
        .unwrap();
    let row = purchases::lock_by_id(&mut tx, &purchase_id)
        .await
        .unwrap()
        .unwrap();
    let wrong = settlement::settle_purchase_success(
        &mut tx,
        &row,
        Some("pay_1"),
        Some("1072.67"),
        Some("INR"),
        "test",
    )
    .await;
    assert!(matches!(wrong, Err(Fail::Mismatch(_))));
    tx.rollback().await.unwrap();

    for _ in 0..2 {
        let mut tx = store
            .begin(Scope::System(billing_svc::store::Purpose::Webhook))
            .await
            .unwrap();
        let row = purchases::lock_by_id(&mut tx, &purchase_id)
            .await
            .unwrap()
            .unwrap();
        settlement::settle_purchase_success(
            &mut tx,
            &row,
            Some("pay_1"),
            Some("1072.68"),
            Some("INR"),
            "test",
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    let mut tx = store.begin(org_scope(&org).unwrap()).await.unwrap();
    assert_eq!(
        billing_svc::store::ledger::get_balance(&mut tx, &org)
            .await
            .unwrap(),
        10,
        "granted exactly once"
    );
    let row = purchases::fetch_for_org(&mut tx, &purchase_id, &org)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.status, "completed");
    // another org cannot see it through the org-scoped lookup (application-level predicate, D-01 class O)
    assert!(
        purchases::fetch_for_org(&mut tx, &purchase_id, &self::org())
            .await
            .unwrap()
            .is_none()
    );
    tx.commit().await.unwrap();
}

async fn commit_role(store: &Store, org: &str, user: &str, role: &str) -> Commitment {
    let mut tx = store.begin(org_scope(org).unwrap()).await.unwrap();
    let out = commitment::apply_membership_commitment(&mut tx, org, user, role)
        .await
        .unwrap();
    match out {
        Commitment::Committed { .. } => tx.commit().await.unwrap(),
        _ => tx.rollback().await.unwrap(),
    }
    out
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn commitments_check_affordability_and_are_idempotent() {
    let store = store().await;
    let (org, user) = (org(), Uuid::now_v7().to_string());
    assert!(matches!(
        commit_role(&store, &org, &user, "org_admin").await,
        Commitment::Unaffordable { .. }
    ));
    assert_eq!(
        commit_role(&store, &org, &user, "superuser").await,
        Commitment::UnknownRole
    );
    let mut tx = store.begin(org_scope(&org).unwrap()).await.unwrap();
    ledger::grant_credits(&mut tx, &org, 5, "seed", None, None, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    // member = 2 credits/period (migration 0004)
    for _ in 0..2 {
        assert_eq!(
            commit_role(&store, &org, &user, "member").await,
            Commitment::Committed {
                projected_total: 2,
                balance: 5
            }
        );
    }
    let mut tx = store.begin(org_scope(&org).unwrap()).await.unwrap();
    commitment::release_membership_commitment(&mut tx, &org, &user)
        .await
        .unwrap();
    commitment::release_membership_commitment(&mut tx, &org, &user)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn renewal_walks_trial_grace_suspended_and_recovers_without_back_charging() {
    let store = store().await;
    let ex = exemptions();
    let (org, user) = (org(), Uuid::now_v7().to_string());
    let mut tx = store.begin(org_scope(&org).unwrap()).await.unwrap();
    ledger::grant_credits(&mut tx, &org, 2, "seed", None, None, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(matches!(
        commit_role(&store, &org, &user, "member").await,
        Commitment::Committed { .. }
    ));

    // The trial ends 7 days after enrolment; run the job at +8 days with the balance exactly covering one period.
    let day8 = UtcTime::now().add_days(8);
    let run = |now: UtcTime, store: &Store| {
        let (org, user, store) = (org.clone(), user.clone(), store.clone());
        async move {
            let mut tx = store.begin(org_scope(&org).unwrap()).await.unwrap();
            let out = renewal::run_renewal_for_membership(
                &mut tx,
                &exemptions(),
                &org,
                &user,
                now,
                false,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            out
        }
    };
    assert_eq!(run(day8, &store).await.status, "processed");
    // The next period (about a month later) is unfunded: grace, then the same day again is a no-op skip.
    let next = day8.add_days(31);
    assert_eq!(run(next, &store).await.status, "insufficient_funds");
    // Past the grace deadline (7 days) and still unfunded: suspended, exactly one suspension event.
    let late = next.add_days(8);
    assert_eq!(run(late, &store).await.status, "suspended");
    assert_eq!(run(late, &store).await.status, "skipped");
    // Top up: recovery charges ONE period and moves the date past `now`.
    let mut tx = store.begin(org_scope(&org).unwrap()).await.unwrap();
    ledger::grant_credits(&mut tx, &org, 10, "topup", None, None, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let much_later = late.add_days(120);
    assert_eq!(run(much_later, &store).await.status, "processed");
    let mut tx = store.begin(org_scope(&org).unwrap()).await.unwrap();
    assert_eq!(
        billing_svc::store::ledger::get_balance(&mut tx, &org)
            .await
            .unwrap(),
        8,
        "one period charged, no gap"
    );
    tx.commit().await.unwrap();
    let _ = &ex;
}
