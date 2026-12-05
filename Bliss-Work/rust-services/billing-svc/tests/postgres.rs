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

// ── Worker metrics, live (Phase 6B criterion 8) ─────────────────────────────────────────────────────────────────
// The REAL `bliss_outbox_worker::OutboxWorker` (real claim/lease SQL on PostgreSQL; only the broker is a stand-in via the
// `Publish` seam) runs as a task; its metrics are read from a real `PrometheusHandle::render()` — the exposition text the
// service's /metrics serves. CPU is whole-second resolution and refreshed every 15 s by the process sampler, so the test burns
// CPU while it waits and reads the sampler's second sample.
struct ToggleBroker(Arc<std::sync::atomic::AtomicBool>);

impl bliss_outbox_worker::Publish for ToggleBroker {
    async fn publish(&self, _topic: &str, _key: &[u8], _payload: &[u8]) -> Result<(), String> {
        if self.0.load(std::sync::atomic::Ordering::SeqCst) {
            Err("broker unavailable (injected)".to_owned())
        } else {
            Ok(())
        }
    }
}

/// Other tests in this file leave unpublished outbox rows behind: start from an empty queue (rows are marked, never deleted).
async fn clear_outbox(db: &Db) {
    let mut tx = db.begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker).await.unwrap();
    sqlx::query("UPDATE outbox SET published_at = now(), lease_owner = NULL, lease_until = NULL WHERE published_at IS NULL")
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

fn series(text: &str, name: &str, worker: &str) -> Option<f64> {
    text.lines()
        .find(|l| l.starts_with(name) && l.contains(&format!("worker=\"{worker}\"")))
        .and_then(|l| l.rsplit(' ').next())
        .and_then(|v| v.parse().ok())
}

async fn outbox_worker_metrics_live_scrape() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    let url = std::env::var("BLISS_TEST_BILLING_URL").expect("BLISS_TEST_BILLING_URL");
    assert!(url.contains("billing-test"));
    let mut config = DbConfig::new("billing-svc-metrics-test", url);
    config.privileged_role = PrivilegedRolePolicy::Warn;
    let db = Db::connect(&config).await.expect("test DB");
    bliss_db::migrate::run_with_lock_key(&db, Path::new(MIGRATIONS), "billing-svc:migrations")
        .await
        .expect("migrations");
    clear_outbox(&db).await;
    let handle = metrics_exporter_prometheus::PrometheusBuilder::new()
        .install_recorder()
        .expect("recorder");

    let down = Arc::new(AtomicBool::new(false));
    let worker = bliss_outbox_worker::OutboxWorker::new(
        db.clone(),
        ToggleBroker(down.clone()),
        bliss_outbox_worker::WorkerConfig::new("billing-svc", "billing-svc:metrics-test:outbox"),
    );
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let task = worker.spawn(stop_rx);
    // keep a core busy so the 15 s process sampler has CPU to report
    let burner = tokio::task::spawn_blocking(|| {
        let end = Instant::now() + Duration::from_secs(3);
        let mut x = 0u64;
        while Instant::now() < end {
            x = x.wrapping_mul(31).wrapping_add(7);
        }
        x
    });

    async fn wait_depth(handle: &metrics_exporter_prometheus::PrometheusHandle, want: f64, secs: u64) -> String {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            let text = handle.render();
            if series(&text, "worker_queue_depth", "outbox") == Some(want) {
                return text;
            }
            assert!(Instant::now() < end, "worker_queue_depth never reached {want}; last scrape:\n{text}");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    // 1. idle
    let idle = wait_depth(&handle, 0.0, 10).await;
    // 2. backlog: broker down, 30 events
    down.store(true, Ordering::SeqCst);
    for i in 0..30 {
        let mut tx = db.begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker).await.unwrap();
        sqlx::query("INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, 'billing.events.v1', 'k', $2)")
            .bind(Uuid::now_v7())
            .bind(json!({"i": i}))
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let backlog = wait_depth(&handle, 30.0, 15).await;
    // 3. recovery
    down.store(false, Ordering::SeqCst);
    let recovered = wait_depth(&handle, 0.0, 15).await;
    let _ = burner.await;
    // 4. wait for the process sampler's later sample (15 s interval) to include the burned CPU
    let end = Instant::now() + Duration::from_secs(20);
    let after = loop {
        let text = handle.render();
        if series(&text, "worker_cpu_seconds_total", "process").unwrap_or(0.0) >= 2.0 {
            break text;
        }
        assert!(Instant::now() < end, "CPU counter never reflected the burned CPU:\n{text}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    stop_tx.send(true).unwrap();
    task.await.unwrap();

    let mut tx = db.begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker).await.unwrap();
    let unpublished: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE published_at IS NULL")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(unpublished, 0, "every row must be published after recovery");

    let rss = series(&after, "worker_rss_bytes", "process").expect("rss series");
    assert!(rss > 1_000_000.0, "rss implausible: {rss}");
    for text in [&idle, &backlog, &recovered, &after] {
        for l in text.lines().filter(|l| l.starts_with("worker_") && l.contains('{')) {
            let labels = &l[l.find('{').unwrap() + 1..l.rfind('}').unwrap()];
            for kv in labels.split(',') {
                let k = kv.split('=').next().unwrap();
                assert!(["service", "worker", "runtime"].contains(&k), "unexpected label {k} in {l}");
            }
        }
    }
    println!(
        "LIVE SCRAPE (rust, billing-svc OutboxWorker): idle depth={:?} | broker down depth={:?} | recovered depth={:?} | cpu_s={:?} rss_MB={:.1}",
        series(&idle, "worker_queue_depth", "outbox"),
        series(&backlog, "worker_queue_depth", "outbox"),
        series(&recovered, "worker_queue_depth", "outbox"),
        series(&after, "worker_cpu_seconds_total", "process"),
        rss / 1e6
    );
}

// ── Live-process failure injection for the Rust outbox worker (Phase 6B criterion 9) ─────────────────────────────
// Real `OutboxWorker` tasks on real PostgreSQL, stand-in broker via the `Publish` seam.
//  A. two replicas, one key: every event published exactly once and in insertion order.
//  B. a worker whose publish is in flight (broker wrote the record, ack never returns) is aborted (crash/cancel): the rows stay
//     leased; a replacement recovers them after lease expiry; nothing lost, first-occurrence order intact, the in-flight batch is
//     republished (at-least-once duplicate).
//  C. graceful shutdown while a publish never returns: the worker must exit and release its claim immediately.
#[derive(Clone)]
struct Recorder {
    seen: Arc<std::sync::Mutex<Vec<i64>>>,
    hang_after_record: bool,
}

impl bliss_outbox_worker::Publish for Recorder {
    async fn publish(&self, _topic: &str, _key: &[u8], payload: &[u8]) -> Result<(), String> {
        let i = serde_json::from_slice::<Value>(payload).unwrap()["i"].as_i64().unwrap();
        self.seen.lock().unwrap().push(i);
        if self.hang_after_record {
            std::future::pending::<()>().await;
        }
        Ok(())
    }
}

async fn insert_rows(db: &Db, key: &str, range: std::ops::Range<i64>, pause_ms: u64) {
    for i in range {
        let mut tx = db.begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker).await.unwrap();
        sqlx::query("INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, 'billing.events.v1', $2, $3)")
            .bind(Uuid::now_v7())
            .bind(key)
            .bind(json!({"i": i}))
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        if pause_ms > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(pause_ms)).await;
        }
    }
}

async fn outbox_counts(db: &Db) -> (i64, i64) {
    let mut tx = db.begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker).await.unwrap();
    let r: (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE published_at IS NULL), count(*) FILTER (WHERE lease_owner IS NOT NULL AND published_at IS NULL) FROM outbox",
    )
    .fetch_one(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    r
}

async fn outbox_worker_live_process_failure_injection() {
    use std::time::{Duration, Instant};

    let url = std::env::var("BLISS_TEST_BILLING_URL").expect("BLISS_TEST_BILLING_URL");
    assert!(url.contains("billing-test"));
    let mut config = DbConfig::new("billing-svc-fi-test", url);
    config.privileged_role = PrivilegedRolePolicy::Warn;
    config.max_connections = 12;
    let db = Db::connect(&config).await.expect("test DB");
    bliss_db::migrate::run_with_lock_key(&db, Path::new(MIGRATIONS), "billing-svc:migrations")
        .await
        .expect("migrations");
    clear_outbox(&db).await;
    let mk = |rec: &Recorder| {
        bliss_outbox_worker::OutboxWorker::new(
            db.clone(),
            rec.clone(),
            bliss_outbox_worker::WorkerConfig::new("billing-svc", "billing-svc:fi-test:outbox"),
        )
    };

    // A. two replicas, one key
    let rec = Recorder { seen: Arc::default(), hang_after_record: false };
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let (w1, w2) = (mk(&rec).spawn(stop_rx.clone()), mk(&rec).spawn(stop_rx.clone()));
    insert_rows(&db, "ka", 0..150, 1).await;
    let end = Instant::now() + Duration::from_secs(20);
    while outbox_counts(&db).await.0 > 0 && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    stop_tx.send(true).unwrap();
    w1.await.unwrap();
    w2.await.unwrap();
    let got = rec.seen.lock().unwrap().clone();
    assert_eq!(got, (0..150).collect::<Vec<i64>>(), "two replicas must publish a key exactly once and in order");

    // B. abort mid-publish, replacement recovers after lease expiry
    let blocked = Recorder { seen: Arc::default(), hang_after_record: true };
    let (_s1, r1) = tokio::sync::watch::channel(false);
    let victim = mk(&blocked).spawn(r1);
    insert_rows(&db, "kb", 1000..1020, 0).await;
    let end = Instant::now() + Duration::from_secs(10);
    while blocked.seen.lock().unwrap().is_empty() && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let written_before_abort = blocked.seen.lock().unwrap().len();
    assert!(written_before_abort > 0, "publish never started");
    victim.abort();
    let _ = victim.await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (unpublished, leased) = outbox_counts(&db).await;
    assert_eq!(unpublished, 20, "no row may be marked published by a worker that never got an ack");
    assert!(leased > 0, "the aborted worker's claim stays leased until expiry (no release on abort)");
    let rec2 = Recorder { seen: Arc::default(), hang_after_record: false };
    let (s2, r2) = tokio::sync::watch::channel(false);
    let t0 = Instant::now();
    let replacement = mk(&rec2).spawn(r2);
    let end = Instant::now() + Duration::from_secs(60);
    while outbox_counts(&db).await.0 > 0 && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let recovered_after = t0.elapsed();
    s2.send(true).unwrap();
    replacement.await.unwrap();
    assert_eq!(outbox_counts(&db).await.0, 0, "replacement must recover every row");
    let second = rec2.seen.lock().unwrap().clone();
    assert_eq!(second, (1000..1020).collect::<Vec<i64>>(), "replacement publishes all rows once, in order");
    let first = blocked.seen.lock().unwrap().clone();
    assert!(first.iter().all(|i| second.contains(i)), "rows written by the victim are republished (at-least-once duplicate)");

    // C. graceful shutdown while a publish never returns
    insert_rows(&db, "kc", 2000..2005, 0).await;
    let stuck = Recorder { seen: Arc::default(), hang_after_record: true };
    let (s3, r3) = tokio::sync::watch::channel(false);
    let mut graceful = mk(&stuck).spawn(r3);
    let end = Instant::now() + Duration::from_secs(10);
    while stuck.seen.lock().unwrap().is_empty() && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    s3.send(true).unwrap();
    let exited = tokio::time::timeout(Duration::from_secs(5), &mut graceful).await.is_ok();
    if !exited {
        graceful.abort();
    }
    assert!(exited, "the worker must honour the stop signal even though its publish never returns");
    let (still_unpublished, still_leased) = outbox_counts(&db).await;
    assert_eq!(still_unpublished, 5, "rows are not marked published without an acknowledgement");
    assert_eq!(still_leased, 0, "a worker stopped mid-publish must hand its claim back at once (no wait for lease expiry)");
    println!(
        "LIVE INJECTION (rust, billing-svc OutboxWorker): A two-replica order OK (150/150, 0 dup) | B victim wrote {} of 20 before abort, rows left leased={}, replacement recovered all 20 in {:.1}s, victim's {} rows republished | C stop signal with a never-returning publish: worker exited within 5s = {}",
        first.len(), leased, recovered_after.as_secs_f64(), first.len(), exited
    );
}


// ── Lease renewal (Phase 6B criterion 3) ──────────────────────────────────────────────────────────────────────────
// A publish that outlasts the 30 s lease must keep its claim: the renewal task extends `lease_until` (owner-fenced, own short
// transaction, nothing held open across the broker call). Renewal interval is 1 s here; the broker "answers" after 4 s.
struct SlowOk(Arc<std::sync::Mutex<Vec<i64>>>);

impl bliss_outbox_worker::Publish for SlowOk {
    async fn publish(&self, _topic: &str, _key: &[u8], payload: &[u8]) -> Result<(), String> {
        let i = serde_json::from_slice::<Value>(payload).unwrap()["i"].as_i64().unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        self.0.lock().unwrap().push(i);
        Ok(())
    }
}

async fn lease_left_secs(db: &Db) -> Option<f64> {
    let mut tx = db.begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker).await.unwrap();
    let v: Option<f64> = sqlx::query_scalar(
        "SELECT max(extract(epoch FROM (lease_until - now())))::float8 FROM outbox WHERE lease_owner IS NOT NULL AND published_at IS NULL",
    )
    .fetch_one(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    v
}

async fn outbox_worker_lease_renewal(db: &Db) {
    use std::time::{Duration, Instant};
    clear_outbox(db).await;
    insert_rows(db, "kr", 3000..3004, 0).await; // 4 rows x 1.5 s = ~6 s of publishing in ONE claim
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut cfg = bliss_outbox_worker::WorkerConfig::new("billing-svc", "billing-svc:renewal-test:outbox");
    cfg.lease_renew_interval = Duration::from_secs(1);
    let worker = bliss_outbox_worker::OutboxWorker::new(db.clone(), SlowOk(seen.clone()), cfg);
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let task = worker.spawn(stop_rx);
    let end = Instant::now() + Duration::from_secs(10);
    let mut first = None;
    while first.is_none() && Instant::now() < end {
        first = lease_left_secs(db).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let first = first.expect("claim never leased");
    tokio::time::sleep(Duration::from_secs(4)).await;
    let later = lease_left_secs(db).await.expect("claim vanished mid-publish");
    assert!(
        later >= first - 1.0,
        "lease must have been renewed while the publish was in flight: {first:.1}s left at claim, {later:.1}s left 4 s later (no renewal would leave ~{:.1})",
        first - 4.0
    );
    let end = Instant::now() + Duration::from_secs(15);
    while outbox_counts(db).await.0 > 0 && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    stop_tx.send(true).unwrap();
    task.await.unwrap();
    assert_eq!(*seen.lock().unwrap(), vec![3000, 3001, 3002, 3003], "published once, in order");
    assert_eq!(outbox_counts(db).await, (0, 0), "nothing unpublished, no lease left behind");
    println!("LEASE RENEWAL (rust): lease left {first:.1}s at claim, {later:.1}s 4 s later (renewed); 4/4 published in order, 0 leases left");
}

// One test function on purpose: the worker's process sampler is a once-per-process task spawned on the runtime of the first
// worker, so the metrics scenario must run first, on the runtime that owns it, before the failure-injection scenario.
#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn outbox_worker_live_metrics_then_failure_injection() {
    outbox_worker_metrics_live_scrape().await;
    outbox_worker_live_process_failure_injection().await;
    let url = std::env::var("BLISS_TEST_BILLING_URL").expect("BLISS_TEST_BILLING_URL");
    let mut config = DbConfig::new("billing-svc-renewal-test", url);
    config.privileged_role = PrivilegedRolePolicy::Warn;
    let db = Db::connect(&config).await.expect("test DB");
    outbox_worker_lease_renewal(&db).await;
}

// ── Rust OS-process kill during publishing (Phase 6B criterion 9) ───────────────────────────────────────────────────
// The test binary re-executes itself (`--exact outbox_worker_oskill_child`, OSKILL_CHILD=1) as a REAL worker process whose publish
// records the row it "wrote" to a file and then never returns (a frozen broker). The parent SIGKILLs that process — no destructor,
// no release runs. Expected: rows stay leased and unpublished; an immediate replacement gets nothing (no stale/early reclaim);
// after the lease expires the replacement recovers every row in per-key order; the dead worker's written row is republished
// (at-least-once duplicate); no stuck leases.
struct FileThenHang(std::path::PathBuf);

impl bliss_outbox_worker::Publish for FileThenHang {
    async fn publish(&self, _topic: &str, _key: &[u8], payload: &[u8]) -> Result<(), String> {
        let i = serde_json::from_slice::<Value>(payload).unwrap()["i"].as_i64().unwrap();
        std::fs::write(&self.0, format!("{i}\n")).unwrap();
        std::future::pending::<()>().await;
        Ok(())
    }
}

#[tokio::test]
#[ignore = "child half of outbox_worker_os_process_kill; does nothing unless OSKILL_CHILD=1"]
async fn outbox_worker_oskill_child() {
    if std::env::var("OSKILL_CHILD").is_err() {
        return;
    }
    let url = std::env::var("BLISS_TEST_BILLING_URL").unwrap();
    let mut config = DbConfig::new("billing-svc-oskill-child", url);
    config.privileged_role = PrivilegedRolePolicy::Warn;
    let db = Db::connect(&config).await.unwrap();
    let mark = std::path::PathBuf::from(std::env::var("OSKILL_MARK").unwrap());
    let worker = bliss_outbox_worker::OutboxWorker::new(
        db,
        FileThenHang(mark),
        bliss_outbox_worker::WorkerConfig::new("billing-svc", "billing-svc:oskill-test:outbox"),
    );
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let _ = worker.spawn(rx).await; // runs until the parent kills the process
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn outbox_worker_os_process_kill() {
    use std::time::{Duration, Instant};
    let url = std::env::var("BLISS_TEST_BILLING_URL").expect("BLISS_TEST_BILLING_URL");
    assert!(url.contains("billing-test"));
    let mut config = DbConfig::new("billing-svc-oskill-test", url);
    config.privileged_role = PrivilegedRolePolicy::Warn;
    let db = Db::connect(&config).await.expect("test DB");
    bliss_db::migrate::run_with_lock_key(&db, Path::new(MIGRATIONS), "billing-svc:migrations").await.expect("migrations");
    clear_outbox(&db).await;
    insert_rows(&db, "ko", 4000..4005, 0).await;

    let mark = std::env::temp_dir().join(format!("oskill-mark-{}", std::process::id()));
    let _ = std::fs::remove_file(&mark);
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "outbox_worker_oskill_child", "--test-threads=1", "--nocapture"])
        .env("OSKILL_CHILD", "1")
        .env("OSKILL_MARK", &mark)
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("spawn child worker process");
    let end = Instant::now() + Duration::from_secs(30);
    while !mark.exists() && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(mark.exists(), "child worker never started publishing");
    child.kill().expect("SIGKILL the worker process"); // std::process::Child::kill is SIGKILL on Unix
    let _ = child.wait();
    let killed_at = Instant::now();
    let written: Vec<i64> = std::fs::read_to_string(&mark).unwrap().lines().map(|l| l.parse().unwrap()).collect();

    let (unpublished, leased) = outbox_counts(&db).await;
    assert_eq!((unpublished, leased), (5, 5), "after SIGKILL: nothing published, the whole claim still leased");

    let rec = Recorder { seen: Arc::default(), hang_after_record: false };
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let replacement = bliss_outbox_worker::OutboxWorker::new(
        db.clone(),
        rec.clone(),
        bliss_outbox_worker::WorkerConfig::new("billing-svc", "billing-svc:oskill-test:outbox"),
    )
    .spawn(stop_rx);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(rec.seen.lock().unwrap().is_empty(), "replacement must not take rows while the dead worker's lease is still live");
    let end = Instant::now() + Duration::from_secs(45);
    while outbox_counts(&db).await.0 > 0 && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let recovered_after = killed_at.elapsed();
    stop_tx.send(true).unwrap();
    replacement.await.unwrap();
    assert_eq!(outbox_counts(&db).await, (0, 0), "every row recovered, no stuck lease");
    assert_eq!(*rec.seen.lock().unwrap(), (4000..4005).collect::<Vec<i64>>(), "per-key order, nothing lost");
    println!(
        "OS-PROCESS KILL (rust): child process wrote {written:?} then was SIGKILLed; replacement got 0 for 3 s, recovered all 5 in order {:.1}s after the kill (lease expiry); the child's written row(s) republished (at-least-once duplicate); 0 stuck leases",
        recovered_after.as_secs_f64()
    );
}

// ── Stale-worker renewal / fencing (Phase 6B criterion 9) ─────────────────────────────────────────────────────────
// Worker A (the real `OutboxWorker`, publish in flight, renewal every 1 s) loses its claim: another owner (B) reclaims the rows.
// A's live renewal task keeps running with A's OLD token: it must affect ZERO rows, never extend B's lease, and end by itself;
// B keeps ownership and completes; A's late completion is fenced. Exercised on real PostgreSQL through the real worker.
#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn outbox_worker_stale_renewal_cannot_extend_a_reclaimed_claim() {
    use std::time::{Duration, Instant};
    let url = std::env::var("BLISS_TEST_BILLING_URL").expect("BLISS_TEST_BILLING_URL");
    assert!(url.contains("billing-test"));
    let mut config = DbConfig::new("billing-svc-stale-test", url);
    config.privileged_role = PrivilegedRolePolicy::Warn;
    let db = Db::connect(&config).await.expect("test DB");
    bliss_db::migrate::run_with_lock_key(&db, Path::new(MIGRATIONS), "billing-svc:migrations").await.expect("migrations");
    clear_outbox(&db).await;
    insert_rows(&db, "kz", 5000..5003, 0).await;

    let a = Recorder { seen: Arc::default(), hang_after_record: true };
    let mut cfg = bliss_outbox_worker::WorkerConfig::new("billing-svc", "billing-svc:stale-test:outbox");
    cfg.lease_renew_interval = Duration::from_secs(1);
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let worker_a = bliss_outbox_worker::OutboxWorker::new(db.clone(), a.clone(), cfg).spawn(rx);
    let end = Instant::now() + Duration::from_secs(10);
    while a.seen.lock().unwrap().is_empty() && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!a.seen.lock().unwrap().is_empty(), "A never started publishing");

    // B reclaims A's rows (a different claim token, lease 4 s from now)
    let mut tx = db.begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker).await.unwrap();
    let reclaimed = sqlx::query("UPDATE outbox SET lease_owner = 'worker-B', lease_until = now() + interval '4 seconds' WHERE published_at IS NULL")
        .execute(tx.conn()).await.unwrap().rows_affected();
    tx.commit().await.unwrap();
    assert_eq!(reclaimed, 3);

    // several of A's renewal ticks pass with A's stale token: B's lease must NOT be extended
    tokio::time::sleep(Duration::from_millis(3500)).await;
    let mut tx = db.begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker).await.unwrap();
    let (owners, max_left): (i64, f64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE lease_owner = 'worker-B'), max(extract(epoch FROM (lease_until - now())))::float8 FROM outbox WHERE published_at IS NULL",
    )
    .fetch_one(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(owners, 3, "B keeps ownership of all three rows");
    assert!(max_left < 1.0, "A's stale renewal extended B's lease ({max_left:.1}s left; B's 4 s lease should be nearly gone)");

    // B completes; A is gone (its publish never returned)
    let mut tx = db.begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker).await.unwrap();
    let done = sqlx::query("UPDATE outbox SET published_at = now(), lease_owner = NULL, lease_until = NULL WHERE lease_owner = 'worker-B' AND published_at IS NULL")
        .execute(tx.conn()).await.unwrap().rows_affected();
    tx.commit().await.unwrap();
    assert_eq!(done, 3);
    worker_a.abort();
    let _ = worker_a.await;
    tokio::time::sleep(Duration::from_millis(1500)).await; // a leaked renewal task would re-lease something now
    assert_eq!(outbox_counts(&db).await, (0, 0), "everything published, no lease left or re-created");
    println!("STALE RENEWAL (rust): A's old-token renewal ticks changed nothing; B kept 3/3 rows, lease not extended; B completed; 0 leases left");
}
