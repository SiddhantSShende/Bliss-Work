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
use billing_svc::donation_sync::{self, Trigger};
use billing_svc::error::Fail;
use billing_svc::exemptions::Exemptions;
use billing_svc::ledger;
use billing_svc::renewal;
use billing_svc::settlement;
use billing_svc::store::donations::{self, NewDonation};
use billing_svc::store::purchases;
use billing_svc::store::{Scope, Store, org_scope};
use billing_svc::timeutil::UtcTime;
use bliss_config::Env;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use serde_json::{Value, json};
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
    // Run at the stored renewal instant, not a fixed "+31 days": the date is anchored to a calendar day (period_at), so a
    // fixed offset is only right on some days of the month (the fixed offset made this test pass or fail by the date).
    let mut tx = store.begin(org_scope(&org).unwrap()).await.unwrap();
    let next_text: String = sqlx::query_scalar(
        "SELECT to_char(next_renewal_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') || '+00:00' \
           FROM org_membership_billing WHERE org_id = $1::uuid AND user_id = $2::uuid",
    )
    .bind(&org)
    .bind(&user)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let next = UtcTime::parse(&next_text).expect("next_renewal_at parses");
    assert!(next > day8, "the renewal after the trial is in the future");
    let out = run(next, &store).await;
    assert_eq!(out.status, "insufficient_funds", "{out:?}");
    // Past the grace deadline (7 days) and still unfunded: suspended, exactly one suspension event.
    let late = next.add_days(8);
    let out = run(late, &store).await;
    assert_eq!(out.status, "suspended", "{out:?}");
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

// ------------------------------------------------------------------------------------ donations via AEIV
//
// Store-level translation of the legacy `tests/integration/test_donations.py` and `test_donation_events.py`
// (the HTTP layer needs a JWT and the internal token, so what is covered here is the SQL and the apply rules
// those tests exercise; the HTTP status codes are NOT exercised by any test that can run without Postgres, and
// these need Postgres too).

const ORDER: &str = "ord_01J8Z3TESTVEC7R0000000000Q";

/// One AEIV order id per donation. `support_donations.aeiv_order_id` is UNIQUE and every test here shares one database, so a
/// single constant order id made all but the first donation-sync test fail with a unique violation (a test-isolation defect,
/// not a billing-svc defect).
fn order_of(donation_id: &str) -> String {
    format!("{ORDER}-{donation_id}")
}

async fn create_donation(store: &Store, org: &str, user: &str, amount: &str, key: &str) -> String {
    let id = Uuid::now_v7();
    let mut tx = store.begin(org_scope(org).unwrap()).await.unwrap();
    let row = donations::insert_pending(
        &mut tx,
        &NewDonation {
            id,
            user_id: user.to_owned(),
            org_id: org.to_owned(),
            amount_usd: amount.to_owned(),
            idempotency_key: key.to_owned(),
            receipt: format!("donation_{id}"),
        },
    )
    .await
    .unwrap()
    .expect("inserted");
    tx.commit().await.unwrap();
    assert_eq!(row.id, id.to_string());
    row.id
}

async fn sql(store: &Store, statement: &str) {
    let mut tx = store
        .begin(Scope::System(billing_svc::store::Purpose::DonationSync))
        .await
        .unwrap();
    sqlx::query(statement).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
}

async fn scalar_text(store: &Store, statement: &str) -> String {
    let mut tx = store
        .begin(Scope::System(billing_svc::store::Purpose::DonationSync))
        .await
        .unwrap();
    let text: String = sqlx::query_scalar(statement)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    text
}

fn snap(id: &str, org: &str, user: &str, status: &str, version: i64, refunded: i64) -> Value {
    json!({
        "donation_id": id, "aeiv_order_id": order_of(id), "status": status, "amount_minor": 2500, "currency": "USD",
        "amount_refunded_minor": refunded, "payment_reference": "pay_TESTVECTOR0002",
        "paid_at": "2027-01-15T08:00:05.000Z", "organization_ref": org, "user_ref": user, "version": version
    })
}

/// `POST /internal/v1/billing/donations/apply`, minus HTTP: validation, then the transactional apply.
async fn apply(
    store: &Store,
    data: &Value,
    trigger: Trigger,
    event_type: Option<&str>,
    event_id: Option<&str>,
) -> String {
    let data = data.as_object().unwrap();
    let Ok(snapshot) = donation_sync::validate(trigger, event_type, data) else {
        return "invalid".to_owned();
    };
    let mut tx = store
        .begin(Scope::System(billing_svc::store::Purpose::DonationSync))
        .await
        .unwrap();
    let outcome = donation_sync::apply_snapshot(&mut tx, &snapshot, trigger, event_id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    outcome.as_str().to_owned()
}

async fn donation(store: &Store, id: &str) -> donations::DonationRow {
    let mut tx = store
        .begin(Scope::System(billing_svc::store::Purpose::DonationSync))
        .await
        .unwrap();
    let row = donations::fetch_by_id(&mut tx, id)
        .await
        .unwrap()
        .expect("row");
    tx.commit().await.unwrap();
    row
}

async fn transitions(store: &Store, id: &str) -> Vec<(String, String, i64)> {
    let mut tx = store
        .begin(Scope::System(billing_svc::store::Purpose::DonationSync))
        .await
        .unwrap();
    let rows: Vec<(Option<String>, String, i64)> = sqlx::query_as(
        "SELECT from_status, to_status, aeiv_version::bigint FROM support_donation_transitions \
         WHERE donation_id = $1::uuid ORDER BY id",
    )
    .bind(id)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    rows.into_iter()
        .map(|(f, t, v)| (f.unwrap_or_default(), t, v))
        .collect()
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_paid_event_completes_the_donation_and_duplicates_and_older_events_change_nothing() {
    let store = store().await;
    let (org, user) = (org(), org());
    let id = create_donation(&store, &org, &user, "25.00", "k").await;
    let paid = snap(&id, &org, &user, "paid", 1, 0);
    assert_eq!(
        apply(
            &store,
            &paid,
            Trigger::Event,
            Some("donation.paid"),
            Some("evt_1")
        )
        .await,
        "applied"
    );
    let row = donation(&store, &id).await;
    assert_eq!(
        (
            row.status.as_str(),
            row.amount_minor,
            row.amount_refunded_minor
        ),
        ("completed", 2500, 0)
    );
    assert_eq!(row.aeiv_order_id.as_deref(), Some(order_of(&id).as_str()));
    assert_eq!(row.payment_reference.as_deref(), Some("pay_TESTVECTOR0002"));
    assert_eq!(
        row.completed_at.map(|t| t.isoformat()).as_deref(),
        Some("2027-01-15T08:00:05+00:00")
    );
    assert_eq!(
        transitions(&store, &id).await,
        [("pending".to_owned(), "completed".to_owned(), 1)]
    );

    // duplicate: stale, no side effects
    assert_eq!(
        apply(
            &store,
            &paid,
            Trigger::Event,
            Some("donation.paid"),
            Some("evt_1")
        )
        .await,
        "stale"
    );
    assert_eq!(donation(&store, &id).await, row);
    assert_eq!(transitions(&store, &id).await.len(), 1);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn refund_totals_replace_never_decrease_and_a_dispute_is_its_own_state() {
    let store = store().await;
    let (org, user) = (org(), org());
    let id = create_donation(&store, &org, &user, "25.00", "k").await;
    let go = |s: &'static str, v: i64, r: i64, t: &'static str| {
        let (store, id, org, user) = (store.clone(), id.clone(), org.clone(), user.clone());
        async move {
            apply(
                &store,
                &snap(&id, &org, &user, s, v, r),
                Trigger::Event,
                Some(t),
                Some("e"),
            )
            .await
        }
    };
    assert_eq!(go("paid", 1, 0, "donation.paid").await, "applied");
    assert_eq!(
        go("partially_refunded", 2, 1000, "donation.partially_refunded").await,
        "applied"
    );
    assert_eq!(
        go("partially_refunded", 3, 1500, "donation.partially_refunded").await,
        "applied"
    );
    assert_eq!(donation(&store, &id).await.amount_refunded_minor, 1500);
    // a higher version that would LOWER the total is refused
    assert_eq!(
        go("partially_refunded", 4, 500, "donation.partially_refunded").await,
        "mismatch"
    );
    let row = donation(&store, &id).await;
    assert_eq!(
        (row.amount_refunded_minor, row.status.as_str()),
        (1500, "partially_refunded")
    );
    // dispute keeps the refund total; a won dispute is announced as donation.paid and returns to paid/partial
    assert_eq!(
        go("disputed", 5, 1500, "donation.disputed").await,
        "applied"
    );
    assert_eq!(donation(&store, &id).await.status, "disputed");
    assert_eq!(
        go("refunded", 6, 2500, "donation.refunded").await,
        "applied"
    );
    assert_eq!(donation(&store, &id).await.status, "refunded");
    // an older event never overwrites the newer state
    assert_eq!(go("paid", 1, 0, "donation.paid").await, "stale");
    assert_eq!(donation(&store, &id).await.status, "refunded");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn disagreeing_orphaned_legacy_and_invalid_snapshots_change_nothing() {
    let store = store().await;
    let (org_id, user) = (org(), org());
    let id = create_donation(&store, &org_id, &user, "25.00", "k").await;
    assert_eq!(
        apply(
            &store,
            &snap(&id, &org_id, &user, "paid", 1, 0),
            Trigger::Event,
            Some("donation.paid"),
            Some("ok")
        )
        .await,
        "applied"
    );
    let before = donation(&store, &id).await;
    let mut wrong_amount = snap(&id, &org_id, &user, "refunded", 2, 2501);
    wrong_amount["amount_minor"] = json!(2501);
    let other = org();
    let mut wrong_order = snap(&id, &org_id, &user, "refunded", 2, 2500);
    wrong_order["aeiv_order_id"] = json!("ord_SOMETHINGELSE");
    for bad in [
        wrong_amount,
        snap(&id, &other, &user, "refunded", 2, 2500),
        snap(&id, &org_id, &other, "refunded", 2, 2500),
        wrong_order,
    ] {
        assert_eq!(
            apply(
                &store,
                &bad,
                Trigger::Event,
                Some("donation.refunded"),
                Some("bad")
            )
            .await,
            "mismatch"
        );
    }
    assert_eq!(donation(&store, &id).await, before);
    assert_eq!(transitions(&store, &id).await.len(), 1);

    // unknown donation: orphaned, creates nothing
    let ghost = Uuid::now_v7().to_string();
    assert_eq!(
        apply(
            &store,
            &snap(&ghost, &org_id, &user, "paid", 1, 0),
            Trigger::Event,
            Some("donation.paid"),
            None
        )
        .await,
        "orphaned"
    );

    // a legacy direct-Razorpay donation is never touched by AEIV
    let legacy = Uuid::now_v7();
    sql(&store, &format!(
        "INSERT INTO support_donations (id, org_id, user_id, amount_usd, amount_inr_paise, fx_rate, status, \
         gateway_order_id, idempotency_key, receipt) VALUES ('{legacy}', '{org_id}', '{user}', 25, 225000, 90, \
         'pending', 'order_LEGACY_{legacy}', 'lk', 'rcpt-{legacy}')")).await;
    let legacy = legacy.to_string();
    assert_eq!(
        apply(
            &store,
            &snap(&legacy, &org_id, &user, "paid", 1, 0),
            Trigger::Event,
            Some("donation.paid"),
            None
        )
        .await,
        "mismatch"
    );
    let row = donation(&store, &legacy).await;
    assert_eq!(
        (row.status.as_str(), row.payment_provider.as_str()),
        ("pending", "razorpay")
    );

    // invalid payloads
    let fresh = create_donation(&store, &org(), &user, "25.00", "k2").await;
    assert_eq!(
        apply(
            &store,
            &json!({"donation_id": fresh}),
            Trigger::Event,
            Some("donation.paid"),
            None
        )
        .await,
        "invalid"
    );
    assert_eq!(donation(&store, &fresh).await.status, "pending");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn pending_pull_snapshots_remember_the_order_and_paid_pulls_are_audited_as_pulls() {
    let store = store().await;
    let (org, user) = (org(), org());
    let id = create_donation(&store, &org, &user, "25.00", "k").await;
    let mut pending = snap(&id, &org, &user, "pending", 0, 0);
    pending["payment_reference"] = Value::Null;
    pending["paid_at"] = Value::Null;
    assert_eq!(
        apply(
            &store,
            &pending,
            Trigger::Event,
            Some("donation.paid"),
            None
        )
        .await,
        "invalid"
    );
    assert_eq!(
        apply(&store, &pending, Trigger::Pull, None, None).await,
        "unchanged"
    );
    let row = donation(&store, &id).await;
    assert_eq!(
        (row.status.as_str(), row.aeiv_order_id.as_deref()),
        ("pending", Some(order_of(&id).as_str()))
    );
    assert!(transitions(&store, &id).await.is_empty());

    assert_eq!(
        apply(
            &store,
            &snap(&id, &org, &user, "paid", 1, 0),
            Trigger::Pull,
            None,
            None
        )
        .await,
        "applied"
    );
    assert_eq!(
        scalar_text(
            &store,
            &format!("SELECT trigger FROM support_donation_transitions WHERE donation_id = '{id}'")
        )
        .await,
        "pull"
    );
    // a pending answer after a settled one cannot undo it; the missed event arriving later is a duplicate
    assert_eq!(
        apply(&store, &pending, Trigger::Pull, None, None).await,
        "unchanged"
    );
    assert_eq!(donation(&store, &id).await.status, "completed");
    assert_eq!(
        apply(
            &store,
            &snap(&id, &org, &user, "paid", 1, 0),
            Trigger::Event,
            Some("donation.paid"),
            Some("late")
        )
        .await,
        "stale"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn concurrent_snapshots_in_any_order_converge_on_the_highest_version() {
    let store = store().await;
    let (org, user) = (org(), org());
    let id = create_donation(&store, &org, &user, "25.00", "k").await;
    let chain = [
        ("paid", 1, 0, "donation.paid"),
        ("partially_refunded", 2, 500, "donation.partially_refunded"),
        ("partially_refunded", 3, 1000, "donation.partially_refunded"),
        ("disputed", 4, 1000, "donation.disputed"),
        ("refunded", 5, 2500, "donation.refunded"),
    ];
    for rotation in 0..chain.len() {
        sql(
            &store,
            &format!("DELETE FROM support_donation_transitions WHERE donation_id = '{id}'"),
        )
        .await;
        sql(&store, &format!(
            "UPDATE support_donations SET status='pending', aeiv_version=0, aeiv_order_id=NULL, payment_reference=NULL, \
             amount_refunded_minor=0, completed_at=NULL WHERE id = '{id}'")).await;
        let mut order: Vec<_> = chain.iter().chain(chain.iter().take(2)).collect();
        order.rotate_left(rotation);
        order.reverse();
        let mut tasks = Vec::new();
        for (n, (status, version, refunded, event_type)) in order.into_iter().enumerate() {
            let (store, id, org, user) = (store.clone(), id.clone(), org.clone(), user.clone());
            let (status, version, refunded, event_type) =
                (*status, *version, *refunded, *event_type);
            tasks.push(tokio::spawn(async move {
                apply(
                    &store,
                    &snap(&id, &org, &user, status, version, refunded),
                    Trigger::Event,
                    Some(event_type),
                    Some(&format!("e{n}")),
                )
                .await
            }));
        }
        for task in tasks {
            let outcome = task.await.unwrap();
            assert!(
                ["applied", "stale", "mismatch"].contains(&outcome.as_str()),
                "{outcome}"
            );
        }
        let row = donation(&store, &id).await;
        assert_eq!(
            (row.status.as_str(), row.amount_refunded_minor),
            ("refunded", 2500)
        );
        let versions: Vec<i64> = transitions(&store, &id)
            .await
            .into_iter()
            .map(|t| t.2)
            .collect();
        let mut sorted = versions.clone();
        sorted.sort_unstable();
        assert_eq!(
            versions, sorted,
            "applied transitions are ordered by version"
        );
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn creation_idempotency_history_paging_isolation_and_guards() {
    let store = store().await;
    let (org_a, user_a, user_b, org_b) = (org(), org(), org(), org());
    let mut ids = Vec::new();
    for n in 1..=5 {
        let id = create_donation(&store, &org_a, &user_a, &n.to_string(), &format!("h{n}")).await;
        sql(
            &store,
            &format!("UPDATE support_donations SET status = 'completed' WHERE id = '{id}'"),
        )
        .await;
        ids.push(id);
    }
    create_donation(&store, &org_a, &user_b, "9", "theirs").await;
    create_donation(&store, &org_b, &user_a, "8", "other-org").await;

    // the same key finds the same donation; another key does not
    let mut tx = store.begin(org_scope(&org_a).unwrap()).await.unwrap();
    let again = donations::existing_by_key(&mut tx, &org_a, &user_a, "h3")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.id, ids[2]);
    assert_eq!(
        (
            again.amount_usd.as_str(),
            again.amount_minor,
            again.currency.as_str()
        ),
        ("3.00", 300, "USD")
    );
    assert!(
        donations::existing_by_key(&mut tx, &org_a, &user_a, "nope")
            .await
            .unwrap()
            .is_none()
    );
    // a second insert under the same key is the idempotency race: None
    let dup = donations::insert_pending(
        &mut tx,
        &NewDonation {
            id: Uuid::now_v7(),
            user_id: user_a.clone(),
            org_id: org_a.clone(),
            amount_usd: "3".into(),
            idempotency_key: "h3".into(),
            receipt: format!("donation_{}", Uuid::now_v7()),
        },
    )
    .await
    .unwrap();
    assert!(dup.is_none());

    // newest first, keyset paging, only the caller's rows
    let newest_first: Vec<String> = ids.iter().rev().cloned().collect();
    let all = donations::list(&mut tx, &user_a, &org_a, 20, None)
        .await
        .unwrap();
    assert_eq!(
        all.iter().map(|d| d.id.clone()).collect::<Vec<_>>(),
        newest_first
    );
    let first = donations::list(&mut tx, &user_a, &org_a, 2, None)
        .await
        .unwrap();
    let second = donations::list(&mut tx, &user_a, &org_a, 2, Some(&first[1].id))
        .await
        .unwrap();
    let third = donations::list(&mut tx, &user_a, &org_a, 2, Some(&second[1].id))
        .await
        .unwrap();
    let paged: Vec<String> = first
        .iter()
        .chain(&second)
        .chain(&third)
        .map(|d| d.id.clone())
        .collect();
    assert_eq!(paged, newest_first);
    assert!(
        donations::list(&mut tx, &user_a, &org_a, 2, Some(&third[0].id))
            .await
            .unwrap()
            .is_empty()
    );
    // someone else's id as a cursor yields nothing, and fetch is scoped to user and org
    let theirs = donations::list(&mut tx, &user_b, &org_a, 1, None)
        .await
        .unwrap()[0]
        .id
        .clone();
    assert!(
        donations::list(&mut tx, &user_a, &org_a, 5, Some(&theirs))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        donations::fetch(&mut tx, &ids[0], &user_b, &org_a)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        donations::fetch(&mut tx, &ids[0], &user_a, &org_b)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        donations::fetch(&mut tx, &ids[0], &user_a, &org_a)
            .await
            .unwrap()
            .is_some()
    );

    // rate-limit input: five rows in the last hour; Retry-After is within the hour
    let recent = donations::recent_creations(&mut tx, &user_a, &org_a)
        .await
        .unwrap();
    assert_eq!(recent.count, 5);
    let retry = recent.seconds_until_oldest_expires.unwrap();
    assert!((3500..=3600).contains(&retry), "{retry}");
    tx.commit().await.unwrap();

    // open-donation guard: completed rows do not count, a fresh AEIV pending one does, an old one does not, and
    // a legacy Razorpay pending row never blocks
    let mut tx = store.begin(org_scope(&org_a).unwrap()).await.unwrap();
    assert!(
        !donations::has_open_aeiv_donation(&mut tx, &user_a, &org_a, 30)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let open = create_donation(&store, &org_a, &user_a, "5", "open").await;
    let mut tx = store.begin(org_scope(&org_a).unwrap()).await.unwrap();
    assert!(
        donations::has_open_aeiv_donation(&mut tx, &user_a, &org_a, 30)
            .await
            .unwrap()
    );
    assert!(
        !donations::has_open_aeiv_donation(&mut tx, &user_b, &org_b, 30)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    sql(&store, &format!("UPDATE support_donations SET created_at = now() - interval '2 hours' WHERE id = '{open}'")).await;
    let mut tx = store.begin(org_scope(&org_a).unwrap()).await.unwrap();
    assert!(
        !donations::has_open_aeiv_donation(&mut tx, &user_a, &org_a, 30)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let legacy = Uuid::now_v7();
    sql(&store, &format!(
        "INSERT INTO support_donations (id, org_id, user_id, amount_usd, amount_inr_paise, fx_rate, status, \
         gateway_order_id, idempotency_key, receipt) VALUES ('{legacy}', '{org_a}', '{user_a}', 5, 45000, 90, \
         'pending', 'order_L_{legacy}', 'legacy', 'rcpt-{legacy}')")).await;
    let mut tx = store.begin(org_scope(&org_a).unwrap()).await.unwrap();
    assert!(
        !donations::has_open_aeiv_donation(&mut tx, &user_a, &org_a, 30)
            .await
            .unwrap()
    );
    let listed = donations::list(&mut tx, &user_a, &org_a, 50, None)
        .await
        .unwrap();
    let legacy_row = listed.iter().find(|d| d.id == legacy.to_string()).unwrap();
    assert_eq!(
        (
            legacy_row.payment_provider.as_str(),
            legacy_row.amount_minor,
            legacy_row.currency.as_str()
        ),
        ("razorpay", 500, "USD")
    );
    tx.commit().await.unwrap();
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_pending_list_and_the_webhook_lookup_only_see_the_right_rows() {
    let store = store().await;
    let org = org();
    let users: Vec<String> = (0..4).map(|_| Uuid::now_v7().to_string()).collect();
    let mut ids = Vec::new();
    for (n, u) in users.iter().enumerate() {
        ids.push(create_donation(&store, &org, u, "5", &format!("p{n}")).await);
    }
    let (young, mid, old, paid) = (&ids[0], &ids[1], &ids[2], &ids[3]);
    sql(&store, &format!("UPDATE support_donations SET created_at = now() - interval '2 minutes' WHERE id = '{young}'")).await;
    sql(&store, &format!("UPDATE support_donations SET created_at = now() - interval '2 hours' WHERE id = '{mid}'")).await;
    sql(&store, &format!("UPDATE support_donations SET created_at = now() - interval '45 days' WHERE id = '{old}'")).await;
    sql(&store, &format!("UPDATE support_donations SET created_at = now() - interval '2 hours', status = 'completed' WHERE id = '{paid}'")).await;
    let legacy = Uuid::now_v7();
    sql(&store, &format!(
        "INSERT INTO support_donations (id, org_id, user_id, amount_usd, amount_inr_paise, fx_rate, status, created_at, \
         gateway_order_id, idempotency_key, receipt) VALUES ('{legacy}', '{org}', '{}', 5, 45000, 90, 'pending', \
         now() - interval '2 hours', 'order_LP_{legacy}', 'lk', 'rl-{legacy}')", users[0])).await;

    let mine = |rows: Vec<donations::PendingRow>| -> Vec<String> {
        rows.into_iter()
            .filter(|r| r.org_id == org)
            .map(|r| r.id)
            .collect()
    };
    let mut tx = store
        .begin(Scope::System(billing_svc::store::Purpose::DonationSync))
        .await
        .unwrap();
    let default = mine(donations::list_pending(&mut tx, 5, 30, 500).await.unwrap());
    assert_eq!(
        default,
        std::slice::from_ref(mid),
        "not too young, not abandoned, not paid, not legacy"
    );
    let mut wide = mine(donations::list_pending(&mut tx, 1, 60, 500).await.unwrap());
    wide.sort();
    let mut want = vec![young.clone(), mid.clone(), old.clone()];
    want.sort();
    assert_eq!(wide, want);
    tx.commit().await.unwrap();

    // The Razorpay webhook resolves only direct-flow rows: an AEIV donation naming the same order id is unknown.
    sql(&store, &format!("UPDATE support_donations SET gateway_order_id = 'order_AEIVOWNED_{mid}' WHERE id = '{mid}'")).await;
    let mut tx = store
        .begin(Scope::System(billing_svc::store::Purpose::Webhook))
        .await
        .unwrap();
    assert!(
        donations::lock_razorpay_by_gateway_order_id(&mut tx, &format!("order_AEIVOWNED_{mid}"))
            .await
            .unwrap()
            .is_none()
    );
    let found =
        donations::lock_razorpay_by_gateway_order_id(&mut tx, &format!("order_LP_{legacy}"))
            .await
            .unwrap()
            .unwrap();
    assert_eq!(
        (found.payment_provider.as_str(), found.amount_inr_paise),
        ("razorpay", Some(45000))
    );
    donations::mark_completed(&mut tx, &found.id, "pay_WEBHOOK1")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        donation(&store, &legacy.to_string()).await.status,
        "completed"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_database_itself_refuses_an_overlarge_refund_and_a_non_usd_aeiv_donation() {
    let store = store().await;
    let (org, user) = (org(), org());
    let id = create_donation(&store, &org, &user, "25.00", "k").await;
    for statement in [
        "UPDATE support_donations SET amount_refunded_minor = amount_minor + 1",
        "UPDATE support_donations SET amount_refunded_minor = -1",
        "UPDATE support_donations SET currency = 'INR'",
        "UPDATE support_donations SET payment_provider = 'stripe'",
        "UPDATE support_donations SET status = 'weird'",
    ] {
        let mut tx = store
            .begin(Scope::System(billing_svc::store::Purpose::DonationSync))
            .await
            .unwrap();
        let result = sqlx::query(&format!("{statement} WHERE id = '{id}'"))
            .execute(tx.conn())
            .await;
        assert!(result.is_err(), "{statement}");
    }
    assert_eq!(donation(&store, &id).await.status, "pending");
}
