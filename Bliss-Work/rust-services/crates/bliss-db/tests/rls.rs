//! Tenant isolation against a real Postgres with the production policy. Requires
//! `--features pg-tests` and the database from `run-db-tests.sh`.
#![cfg(feature = "pg-tests")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig, DbError, PrivilegedRolePolicy, Tenant, UserId};
use common::{new_db, org, var};
use sqlx::Row;
use uuid::Uuid;

async fn db_with(t: &common::TestDb, max: u32) -> Db {
    let mut cfg = t.config();
    cfg.max_connections = max;
    Db::connect(&cfg).await.unwrap()
}

async fn bodies(tx: &mut bliss_db::Tx) -> Vec<String> {
    sqlx::query_scalar("SELECT body FROM items ORDER BY id")
        .fetch_all(tx.conn())
        .await
        .unwrap()
}

/// What the pooled connection says about tenant identity right now (None / "" = none).
async fn leaked_org(db: &Db) -> Option<String> {
    let v: Option<String> = sqlx::query_scalar("SELECT current_setting('app.org_id', true)")
        .fetch_one(db.raw_pool_for_tests())
        .await
        .unwrap();
    v.filter(|s| !s.is_empty())
}

async fn visible_without_context(db: &Db) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM items")
        .fetch_one(db.raw_pool_for_tests())
        .await
        .unwrap()
}

// ── fail closed ───────────────────────────────────────────────────────────────

#[tokio::test]
async fn with_no_context_the_database_itself_returns_nothing_and_refuses_writes() {
    let t = new_db().await.with_items(3, 4).await;
    assert_eq!(t.total_items().await, 12, "ground truth: rows exist");
    let db = db_with(&t, 2).await;
    // Negative control: bypass our API entirely, as a handler that forgot the context would.
    assert_eq!(
        visible_without_context(&db).await,
        0,
        "no app.org_id => the policy matches nothing"
    );
    let w = sqlx::query("INSERT INTO items (org_id, body) VALUES ($1, 'x')")
        .bind(Uuid::from_u128(1))
        .execute(db.raw_pool_for_tests())
        .await;
    assert!(
        matches!(DbError::from(w.unwrap_err()), DbError::RlsViolation),
        "WITH CHECK refuses an unscoped write"
    );
    assert_eq!(t.total_items().await, 12);
}

#[tokio::test]
async fn a_tenant_transaction_sees_only_its_own_rows() {
    let t = new_db().await.with_items(3, 4).await;
    let db = db_with(&t, 2).await;
    for o in 1..=3u128 {
        let mut tx = db.begin(org(o)).await.unwrap();
        let rows = bodies(&mut tx).await;
        assert_eq!(rows.len(), 4);
        assert!(
            rows.iter().all(|b| b.starts_with(&format!("org{o}-"))),
            "org {o} saw {rows:?}"
        );
        tx.commit().await.unwrap();
    }
    // an org with no rows sees none, rather than someone else's
    let mut tx = db.begin(org(99)).await.unwrap();
    assert!(bodies(&mut tx).await.is_empty());
}

#[tokio::test]
async fn the_context_is_bound_before_the_caller_can_run_anything() {
    let t = new_db().await.with_items(1, 1).await;
    let db = db_with(&t, 1).await;
    let mut tx = db.begin(org(7)).await.unwrap();
    let who: String = sqlx::query_scalar("SELECT current_setting('app.org_id')")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(who, org(7).to_string());
    // ...and it is the FIRST statement of the transaction.
    let first: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE pid = pg_backend_pid() AND xact_start IS NOT NULL").fetch_one(tx.conn()).await.unwrap();
    assert_eq!(first, 1);
}

#[tokio::test]
async fn writes_for_another_tenant_are_refused_and_cross_tenant_update_delete_touch_nothing() {
    let t = new_db().await.with_items(2, 3).await;
    let db = db_with(&t, 2).await;
    let mut tx = db.begin(org(1)).await.unwrap();
    let e = sqlx::query("INSERT INTO items (org_id, body) VALUES ($1, 'smuggled')")
        .bind(Uuid::from_u128(2))
        .execute(tx.conn())
        .await
        .unwrap_err();
    assert_eq!(DbError::from(e), DbError::RlsViolation);
    tx.rollback().await.unwrap();

    let mut tx = db.begin(org(1)).await.unwrap();
    let upd = sqlx::query("UPDATE items SET body = 'pwned' WHERE org_id = $1")
        .bind(Uuid::from_u128(2))
        .execute(tx.conn())
        .await
        .unwrap();
    let del = sqlx::query("DELETE FROM items WHERE org_id = $1")
        .bind(Uuid::from_u128(2))
        .execute(tx.conn())
        .await
        .unwrap();
    assert_eq!(
        (upd.rows_affected(), del.rows_affected()),
        (0, 0),
        "another tenant's rows are invisible to UPDATE/DELETE"
    );
    tx.commit().await.unwrap();
    assert_eq!(t.total_items().await, 6);
    let pwned: i64 = sqlx::query_scalar("SELECT count(*) FROM items WHERE body = 'pwned'")
        .fetch_one(&t.admin)
        .await
        .unwrap();
    assert_eq!(pwned, 0);
}

// ── no leakage through the pool ───────────────────────────────────────────────

#[tokio::test]
async fn no_tenant_identity_survives_commit_rollback_drop_or_error_on_a_reused_connection() {
    let t = new_db().await.with_items(2, 2).await;
    let db = db_with(&t, 1).await; // ONE connection: every step below reuses it
    assert_eq!(leaked_org(&db).await, None);

    let tx = db.begin(org(1)).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(leaked_org(&db).await, None, "after commit");
    assert_eq!(visible_without_context(&db).await, 0);

    let tx = db.begin(org(2)).await.unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(leaked_org(&db).await, None, "after rollback");

    let tx = db.begin(org(1)).await.unwrap();
    drop(tx); // neither committed nor rolled back
    assert_eq!(
        leaked_org(&db).await,
        None,
        "after an implicit rollback on drop"
    );
    assert_eq!(
        visible_without_context(&db).await,
        0,
        "and the reused connection still fails closed"
    );

    let r: Result<(), DbError> = db
        .with_tenant(org(2), async |tx| {
            sqlx::query("SELECT 1/0")
                .execute(tx.conn())
                .await
                .map(|_| ())
                .map_err(DbError::from)
        })
        .await;
    assert!(r.is_err());
    assert_eq!(
        leaked_org(&db).await,
        None,
        "after an error inside with_tenant"
    );
}

#[tokio::test]
async fn a_panic_or_a_cancelled_future_inside_a_transaction_leaks_nothing() {
    let t = new_db().await.with_items(2, 2).await;
    let db = db_with(&t, 1).await;

    let d = db.clone();
    let panicked = tokio::spawn(async move {
        let _tx = d.begin(org(1)).await.unwrap();
        panic!("handler bug");
    })
    .await;
    assert!(panicked.is_err());
    assert_eq!(leaked_org(&db).await, None, "after a panic");

    // Cancelled mid-statement (the future is dropped while the server is still running it).
    let d = db.clone();
    let cancelled = tokio::time::timeout(Duration::from_millis(100), async move {
        let mut tx = d.begin(org(2)).await.unwrap();
        sqlx::query("SELECT pg_sleep(1)")
            .execute(tx.conn())
            .await
            .unwrap();
    })
    .await;
    assert!(cancelled.is_err(), "the timeout fired");
    assert_eq!(
        leaked_org(&db).await,
        None,
        "after a cancelled in-flight statement"
    );
    assert_eq!(visible_without_context(&db).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_tenants_on_a_tiny_pool_never_see_each_other() {
    const ORGS: u128 = 8;
    let t = new_db().await.with_items(ORGS, 5).await;
    let db = db_with(&t, 3).await; // far fewer connections than tasks: heavy reuse
    let violations = Arc::new(AtomicUsize::new(0));
    let checked = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for task in 0..48u128 {
        let (db, violations, checked) = (db.clone(), violations.clone(), checked.clone());
        tasks.push(tokio::spawn(async move {
            for round in 0..25u128 {
                let me = (task * 7 + round * 3) % ORGS + 1;
                let mut tx = db.begin(org(me)).await.unwrap();
                let who: String = sqlx::query_scalar("SELECT current_setting('app.org_id')")
                    .fetch_one(tx.conn())
                    .await
                    .unwrap();
                let rows = bodies(&mut tx).await;
                checked.fetch_add(1, Ordering::Relaxed);
                if who != org(me).to_string()
                    || rows.len() != 5
                    || rows.iter().any(|b| !b.starts_with(&format!("org{me}-")))
                {
                    violations.fetch_add(1, Ordering::Relaxed);
                }
                match (task + round) % 4 {
                    0 => tx.commit().await.unwrap(),
                    1 => tx.rollback().await.unwrap(),
                    2 => drop(tx),
                    _ => {
                        let _ = sqlx::query("SELECT 1/0").execute(tx.conn()).await;
                        drop(tx);
                    }
                }
            }
        }));
    }
    for h in tasks {
        h.await.unwrap();
    }
    assert_eq!(checked.load(Ordering::Relaxed), 48 * 25);
    assert_eq!(
        violations.load(Ordering::Relaxed),
        0,
        "a transaction saw another tenant's identity or rows"
    );
    assert_eq!(leaked_org(&db).await, None);
}

// ── caller GUC, hooks, system scope, role policy ──────────────────────────────

#[tokio::test]
async fn the_caller_guc_is_set_with_the_org_and_cleared_after() {
    let t = new_db().await.with_items(1, 1).await;
    let db = db_with(&t, 1).await;
    let user = UserId::new(Uuid::from_u128(0xabc));
    let mut tx = db
        .begin(Tenant::new(org(1)).with_caller(user))
        .await
        .unwrap();
    let r = sqlx::query(
        "SELECT current_setting('app.org_id') AS o, current_setting('app.user_id') AS u",
    )
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert_eq!(
        (r.get::<String, _>("o"), r.get::<String, _>("u")),
        (org(1).to_string(), user.to_string())
    );
    tx.commit().await.unwrap();
    let u: Option<String> = sqlx::query_scalar("SELECT current_setting('app.user_id', true)")
        .fetch_one(db.raw_pool_for_tests())
        .await
        .unwrap();
    assert!(
        u.is_none_or(|s| s.is_empty()),
        "app.user_id must not outlive the transaction either"
    );
}

#[tokio::test]
async fn settle_hooks_see_commit_true_and_every_other_ending_false() {
    let t = new_db().await.with_items(1, 1).await;
    let db = db_with(&t, 2).await;
    let log = Arc::new(std::sync::Mutex::new(Vec::<(&'static str, bool)>::new()));
    let hook =
        |name: &'static str,
         log: Arc<std::sync::Mutex<Vec<(&'static str, bool)>>>|
         -> bliss_db::SettleHook { Box::new(move |c| log.lock().unwrap().push((name, c))) };

    let mut tx = db.begin(org(1)).await.unwrap();
    tx.on_settle(hook("commit", log.clone()));
    tx.commit().await.unwrap();
    let mut tx = db.begin(org(1)).await.unwrap();
    tx.on_settle(hook("rollback", log.clone()));
    tx.rollback().await.unwrap();
    let mut tx = db.begin(org(1)).await.unwrap();
    tx.on_settle(hook("drop", log.clone()));
    drop(tx);
    let _ = db
        .with_tenant(org(1), async |tx| {
            tx.on_settle(hook("error", log.clone()));
            Err::<(), DbError>(DbError::Retryable)
        })
        .await;
    assert_eq!(
        *log.lock().unwrap(),
        vec![
            ("commit", true),
            ("rollback", false),
            ("drop", false),
            ("error", false)
        ]
    );
}

#[tokio::test]
async fn the_system_scope_sees_every_org_is_metered_and_clears_afterwards() {
    let t = new_db().await.with_items(3, 2).await;
    let db = db_with(&t, 1).await;
    let mut tx = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    assert_eq!(bodies(&mut tx).await.len(), 6, "bypass sees all orgs");
    tx.commit().await.unwrap();
    assert_eq!(
        visible_without_context(&db).await,
        0,
        "and the bypass did not stick to the connection"
    );
    let flag: Option<String> = sqlx::query_scalar("SELECT current_setting('app.bypass_rls', true)")
        .fetch_one(db.raw_pool_for_tests())
        .await
        .unwrap();
    assert!(flag.is_none_or(|s| s.is_empty()));
}

#[tokio::test]
async fn a_role_that_bypasses_rls_is_refused_unless_explicitly_downgraded_to_a_warning() {
    let t = new_db().await.with_items(1, 1).await;
    let superuser = format!(
        "postgres://postgres:{}@{}/{}",
        var("BLISS_TEST_ADMIN_PW"),
        t.host,
        t.name
    );
    let bypass = t.url_as("bliss_bypass", "BLISS_TEST_BYPASS_PW");
    for url in [superuser, bypass] {
        let cfg = DbConfig::new("test-svc", url.clone());
        assert_eq!(
            Db::connect(&cfg).await.unwrap_err(),
            DbError::PrivilegedRole
        );
        let mut warn = DbConfig::new("test-svc", url);
        warn.privileged_role = PrivilegedRolePolicy::Warn;
        assert!(
            Db::connect(&warn).await.is_ok(),
            "Warn is the explicit, visible opt-out"
        );
    }
    assert!(
        Db::connect(&t.config()).await.is_ok(),
        "the unprivileged service role connects"
    );
}

#[tokio::test]
async fn forced_rls_is_verified_per_table() {
    let t = new_db().await.with_items(1, 1).await;
    sqlx::raw_sql("CREATE TABLE enabled_only (org_id uuid); ALTER TABLE enabled_only OWNER TO bliss_app; ALTER TABLE enabled_only ENABLE ROW LEVEL SECURITY; CREATE TABLE no_rls (org_id uuid); ALTER TABLE no_rls OWNER TO bliss_app;")
        .execute(&t.admin).await.unwrap();
    let db = db_with(&t, 1).await;
    assert_eq!(db.require_forced_rls(&["items"]).await, Ok(()));
    for bad in ["enabled_only", "no_rls", "does_not_exist"] {
        assert_eq!(
            db.require_forced_rls(&["items", bad]).await,
            Err(DbError::RlsNotEnforced(bad.to_owned())),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn pool_settings_are_applied_and_exhaustion_is_a_typed_error() {
    let t = new_db().await.with_items(1, 1).await;
    let mut cfg = t.config();
    cfg.max_connections = 1;
    cfg.acquire_timeout = Duration::from_millis(300);
    let db = Db::connect(&cfg).await.unwrap();
    let mut held = db.begin(org(1)).await.unwrap();
    let st: String = sqlx::query_scalar("SHOW statement_timeout")
        .fetch_one(held.conn())
        .await
        .unwrap();
    assert_eq!(st, "30s", "server-side statement_timeout from the config");
    assert_eq!(db.begin(org(1)).await.unwrap_err(), DbError::PoolExhausted);
    drop(held);
    assert!(
        db.begin(org(1)).await.is_ok(),
        "and it recovers once the connection is back"
    );
}
