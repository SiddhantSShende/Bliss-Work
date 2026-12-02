//! Multi-tenant isolation (FORCE RLS with the real policies, as the real non-superuser table owner) and transaction rollback
//! (ports of `test_rls_isolation.py`, `test_create_org_lockout.py`'s "a failed signup leaves nothing", and the cross-org parts of the
//! admin/ownership suites).

use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig, OrgId, Tenant};
use serde_json::json;
use uuid::Uuid;

use crate::common::{Env, app_url};

/// Tables that carry the org key (`org_id`, or `id` for `orgs`) and therefore MUST be FORCE-RLS protected, from the legacy migrations
/// (0003, 0005, 0013's `apply_org_isolation` users, 0017, 0026, 0032, 0033, 0034).
const PROTECTED: &[(&str, &str)] = &[
    ("orgs", "id"),
    ("users", "org_id"),
    ("user_roles", "org_id"),
    ("invites", "org_id"),
    ("audit_log", "org_id"),
    ("org_keys", "org_id"),
    ("user_tokens", "org_id"),
    ("invite_batches", "org_id"),
    ("mfa_backup_codes", "org_id"),
    ("org_owner_assignments", "org_id"),
    ("organization_subscriptions", "org_id"),
    ("billing_events", "org_id"),
    ("organization_deletion_jobs", "org_id"),
    ("billing_notifications", "org_id"),
    ("billing_handover_tokens", "org_id"),
    ("subscription_transitions", "org_id"),
    ("complimentary_grants", "org_id"),
];

fn org_id(u: Uuid) -> OrgId {
    OrgId::new(u)
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_service_role_is_unprivileged_and_every_org_table_is_enabled_and_forced() {
    let env = Env::new().await;
    let (su, byp): (bool, bool) =
        sqlx::query_as("SELECT rolsuper, rolbypassrls FROM pg_roles WHERE rolname = current_user")
            .fetch_one(&env.raw)
            .await
            .unwrap();
    assert!(
        !su && !byp,
        "tenant isolation would not apply to a privileged role"
    );
    for (table, _) in PROTECTED {
        let (enabled, forced, policies): (bool, bool, i64) = sqlx::query_as(
            "SELECT c.relrowsecurity, c.relforcerowsecurity, (SELECT count(*) FROM pg_policies p WHERE p.tablename = c.relname) \
             FROM pg_class c WHERE c.oid = to_regclass($1)",
        )
        .bind(*table)
        .fetch_one(&env.admin)
        .await
        .unwrap_or_else(|e| panic!("{table}: {e}"));
        assert!(
            enabled && forced && policies >= 1,
            "{table}: enabled={enabled} forced={forced} policies={policies}"
        );
    }
    // No NEW org-keyed table may appear unprotected: every public table with an org_id column is either listed above or named here
    // with the reason it is exempt.
    let cols: Vec<String> = sqlx::query_scalar(
        "SELECT table_name FROM information_schema.columns WHERE table_schema = 'public' AND column_name = 'org_id' ORDER BY 1",
    )
    .fetch_all(&env.admin)
    .await
    .unwrap();
    let listed: Vec<&str> = PROTECTED.iter().map(|(t, _)| *t).collect();
    let unlisted: Vec<&String> = cols
        .iter()
        .filter(|t| !listed.contains(&t.as_str()))
        .collect();
    let mut unprotected = vec![];
    for t in &unlisted {
        // `deleted_orgs` is the deliberate, documented tombstone outside RLS (0009: "holds no personal data: an id, the slug, ...");
        // views (`org_owner_review`) are not tables.
        let (kind, forced): (String, bool) = sqlx::query_as(
            "SELECT relkind::text, relforcerowsecurity FROM pg_class WHERE oid = to_regclass($1)",
        )
        .bind(t.as_str())
        .fetch_one(&env.admin)
        .await
        .unwrap();
        if kind == "r" && !forced && t.as_str() != "deleted_orgs" {
            unprotected.push(t.as_str());
        }
    }
    assert!(
        unprotected.is_empty(),
        "org-keyed tables without FORCE RLS: {unprotected:?}"
    );
}

/// Two signed-up orgs give rows in most org-keyed tables; every scope sees exactly what it should.
#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_tenant_scope_sees_only_its_own_rows_in_every_protected_table() {
    let env = Env::new().await;
    let a = env.signup("Org A", "a@a.example.com").await;
    let b = env.signup("Org B", "b@b.example.com").await;
    let (ao, bo): (Uuid, Uuid) = (a.org_id.parse().unwrap(), b.org_id.parse().unwrap());
    crate::complimentary::grant(&env, ao, 5).await.unwrap();
    crate::complimentary::grant(&env, bo, 6).await.unwrap();
    // ownership history exists only after a transfer: seed one append-only row per org (as the superuser)
    for (org, owner) in [(ao, &a.user_id), (bo, &b.user_id)] {
        sqlx::query("INSERT INTO org_owner_assignments (org_id, new_owner_id, requested_by, approved_by, reason) VALUES ($1, $2::uuid, 'test', 'test', 'fixture')")
            .bind(org)
            .bind(owner)
            .execute(&env.admin)
            .await
            .unwrap();
    }
    let mut populated: Vec<&str> = vec![];
    for (table, key) in PROTECTED {
        let truth = |org: Uuid| {
            let sql = format!("SELECT count(*) FROM {table} WHERE {key} = '{org}'");
            let admin = env.admin.clone();
            async move {
                sqlx::query_scalar::<_, i64>(&sql)
                    .fetch_one(&admin)
                    .await
                    .unwrap()
            }
        };
        let (na, nb) = (truth(ao).await, truth(bo).await);
        let total: i64 = env
            .scalar_i64(&format!("SELECT count(*) FROM {table}"))
            .await;
        // as org A
        let mut tx = env.db.begin(Tenant::new(org_id(ao))).await.unwrap();
        let seen: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(tx.conn())
            .await
            .unwrap();
        let forged: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {table} WHERE {key} = '{bo}'"
        ))
        .fetch_one(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(seen, na, "{table}: org A must see exactly its own rows");
        assert_eq!(
            forged, 0,
            "{table}: a forged WHERE for org B returns nothing under org A"
        );
        // as org B
        let mut tx = env.db.begin(Tenant::new(org_id(bo))).await.unwrap();
        let seen_b: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(seen_b, nb, "{table}: org B");
        // no scope at all: fail closed
        let none: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&env.raw)
            .await
            .unwrap();
        assert_eq!(none, 0, "{table}: an un-plumbed transaction sees ZERO rows");
        // the trusted bypass sees everything
        let mut tx = env
            .db
            .begin_system(SystemPurpose::AuthPreContext)
            .await
            .unwrap();
        let all: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(all, total, "{table}: bypass");
        if na > 0 && nb > 0 {
            populated.push(table);
        }
    }
    // the isolation checks above are only meaningful where BOTH orgs have rows: name the tables that must be populated
    for must in [
        "orgs",
        "users",
        "user_roles",
        "audit_log",
        "org_keys",
        "user_tokens",
        "organization_subscriptions",
        "complimentary_grants",
        "subscription_transitions",
        "org_owner_assignments",
    ] {
        assert!(
            populated.contains(&must),
            "{must} was not populated for both orgs: {populated:?}"
        );
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_empty_org_guc_fails_closed_not_with_a_cast_error() {
    let env = Env::new().await;
    env.signup("Org A", "a@a.example.com").await;
    let mut conn = env.raw.acquire().await.unwrap();
    sqlx::query("SELECT set_config('app.org_id', '', false)")
        .execute(&mut *conn)
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM orgs")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(n, 0);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn with_check_blocks_cross_org_writes_and_update_delete_cannot_touch_another_org() {
    let env = Env::new().await;
    let ao = env.seed_org("Org A", 1, false).await;
    let bo = env.seed_org("Org B", 0, false).await;
    let b_user = env.seed_bare_user(bo).await;
    let mut tx = env.db.begin(Tenant::new(org_id(ao))).await.unwrap();
    // INSERT into another org
    let r = sqlx::query(
        "INSERT INTO users (id, org_id, username, password_hash) VALUES ($1, $2, 'mallory', 'x')",
    )
    .bind(Uuid::new_v4())
    .bind(bo)
    .execute(tx.conn())
    .await;
    assert!(r.is_err(), "WITH CHECK must reject a cross-org row");
    tx.rollback().await.unwrap();
    // UPDATE / DELETE of another org's row match nothing
    let mut tx = env.db.begin(Tenant::new(org_id(ao))).await.unwrap();
    let upd = sqlx::query("UPDATE users SET username = 'hacked' WHERE id = $1")
        .bind(b_user)
        .execute(tx.conn())
        .await
        .unwrap();
    let del = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(b_user)
        .execute(tx.conn())
        .await
        .unwrap();
    let org_upd = sqlx::query("UPDATE orgs SET name = 'owned' WHERE id = $1")
        .bind(bo)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        (
            upd.rows_affected(),
            del.rows_affected(),
            org_upd.rows_affected()
        ),
        (0, 0, 0)
    );
    let name = env
        .scalar_str(&format!("SELECT username FROM users WHERE id = '{b_user}'"))
        .await;
    assert!(name.is_some_and(|n| n != "hacked"));
    assert_eq!(
        env.scalar_str(&format!("SELECT name FROM orgs WHERE id = '{bo}'"))
            .await
            .as_deref(),
        Some("Org B")
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_bypass_flag_is_transaction_local_and_never_leaks_to_the_next_pooled_use() {
    let env = Env::new().await;
    let a = env.seed_org("Org A", 1, false).await;
    env.seed_org("Org B", 1, false).await;
    let mut cfg = DbConfig::new("auth-svc-test-one-conn", app_url(&env.db_name));
    cfg.max_connections = 1; // force the SAME physical connection to be reused
    let one = Db::connect(&cfg).await.unwrap();
    let mut tx = one
        .begin_system(SystemPurpose::AuthPreContext)
        .await
        .unwrap();
    let inside: i64 = sqlx::query_scalar("SELECT count(*) FROM orgs")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(inside, 2);
    // the next use of the same connection, scoped to org A, must see ONLY org A (a leaked bypass would show both)
    let mut tx = one.begin(Tenant::new(org_id(a))).await.unwrap();
    let mine: i64 = sqlx::query_scalar("SELECT count(*) FROM orgs")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(mine, 1);
    // and a raw, unscoped statement on the very same single-connection pool sees nothing
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&app_url(&env.db_name))
        .await
        .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    sqlx::query("BEGIN").execute(&mut *conn).await.unwrap();
    sqlx::query(
        "SELECT set_config('app.bypass_rls', 'on', true), set_config('app.org_id', $1, true)",
    )
    .bind(a.to_string())
    .execute(&mut *conn)
    .await
    .unwrap();
    sqlx::query("COMMIT").execute(&mut *conn).await.unwrap();
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM orgs")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(
        after, 0,
        "transaction-local GUCs revert at COMMIT (to '', which must fail closed)"
    );
    one.close().await;
}

// ── transaction rollback ─────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_rolled_back_tenant_transaction_leaves_no_trace_and_an_error_aborts_the_whole_unit() {
    let env = Env::new().await;
    let ao = env.seed_org("Org A", 0, false).await;
    let bo = env.seed_org("Org B", 0, false).await;
    let mut tx = env.db.begin(Tenant::new(org_id(ao))).await.unwrap();
    sqlx::query(
        "INSERT INTO users (id, org_id, username, password_hash) VALUES ($1, $2, 'ok-user', 'x')",
    )
    .bind(Uuid::new_v4())
    .bind(ao)
    .execute(tx.conn())
    .await
    .unwrap();
    // a later statement in the same unit fails (cross-org insert): the first insert must not survive
    let bad = sqlx::query(
        "INSERT INTO users (id, org_id, username, password_hash) VALUES ($1, $2, 'bad-user', 'x')",
    )
    .bind(Uuid::new_v4())
    .bind(bo)
    .execute(tx.conn())
    .await;
    assert!(bad.is_err());
    tx.rollback().await.unwrap();
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM users WHERE username IN ('ok-user','bad-user')")
            .await,
        0
    );
    // dropping an uncommitted Tx rolls back too
    {
        let mut tx = env.db.begin(Tenant::new(org_id(ao))).await.unwrap();
        sqlx::query("INSERT INTO users (id, org_id, username, password_hash) VALUES ($1, $2, 'dropped', 'x')")
            .bind(Uuid::new_v4())
            .bind(ao)
            .execute(tx.conn())
            .await
            .unwrap();
    }
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM users WHERE username = 'dropped'")
            .await,
        0
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_signup_that_fails_midway_leaves_nothing_behind_and_can_be_retried() {
    let env = Env::new().await;
    // fail AFTER the org, key material and user rows were written, in the same transaction
    env.exec(
        "CREATE FUNCTION itest_boom() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'simulated failure'; END $$; \
         CREATE TRIGGER itest_boom BEFORE INSERT ON user_roles FOR EACH ROW EXECUTE FUNCTION itest_boom()",
    )
    .await;
    let body = json!({"orgName": "Doomed Org", "email": "x@doomed.example.com", "password": crate::common::PASSWORD, "displayName": "X"});
    let r = env.post("/auth/orgs", None, body.clone()).await;
    assert!(r.status >= 500, "{} {}", r.status, r.text());
    for t in [
        "orgs",
        "users",
        "org_keys",
        "user_roles",
        "organization_subscriptions",
        "audit_log",
        "outbox",
        "user_tokens",
        "routing_directory",
    ] {
        assert_eq!(
            env.scalar_i64(&format!("SELECT count(*) FROM {t}")).await,
            0,
            "{t} must be rolled back"
        );
    }
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM identities").await,
        0,
        "the identity is part of the same unit"
    );
    env.exec("DROP TRIGGER itest_boom ON user_roles; DROP FUNCTION itest_boom()")
        .await;
    let r = env.post("/auth/orgs", None, body).await;
    assert_eq!(
        r.status,
        201,
        "the same name is retryable: no half-created slug was left behind: {}",
        r.text()
    );
}
