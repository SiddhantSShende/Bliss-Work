//! Shared harness: a fresh database per test, a table with the PRODUCTION RLS policy
//! (copied verbatim from services/task-svc/migrations/003_rls.sql), seeded by a superuser
//! (which bypasses RLS) so every test starts from known rows in several orgs.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use bliss_db::{DbConfig, OrgId};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

pub fn var(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} is not set: run crates/bliss-db/tests/run-db-tests.sh (it starts an isolated Postgres and sets it)"))
}

pub fn org(n: u128) -> OrgId {
    OrgId::new(Uuid::from_u128(n))
}

pub struct TestDb {
    pub name: String,
    pub host: String,
    /// A SUPERUSER connection to the test database (bypasses RLS: for seeding and ground truth only).
    pub admin: PgPool,
}

pub async fn new_db() -> TestDb {
    let host = var("BLISS_TEST_PG_HOST");
    let admin_pw = var("BLISS_TEST_ADMIN_PW");
    let name = format!("t_{}", Uuid::new_v4().simple());
    let opts = |db: &str| {
        PgConnectOptions::new()
            .host(&host)
            .username("postgres")
            .password(&admin_pw)
            .database(db)
    };
    let boot = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(opts("postgres"))
        .await
        .unwrap();
    sqlx::query(&format!("CREATE DATABASE \"{name}\" OWNER bliss_app"))
        .execute(&boot)
        .await
        .unwrap();
    boot.close().await;
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(opts(&name))
        .await
        .unwrap();
    TestDb { name, host, admin }
}

impl TestDb {
    pub fn url_as(&self, user: &str, pw_var: &str) -> String {
        format!(
            "postgres://{user}:{}@{}/{}",
            var(pw_var),
            self.host,
            self.name
        )
    }

    pub fn app_url(&self) -> String {
        self.url_as("bliss_app", "BLISS_TEST_APP_PW")
    }

    pub fn config(&self) -> DbConfig {
        DbConfig::new("test-svc", self.app_url())
    }

    /// `items(org_id, body)` with ENABLE + FORCE RLS and the production policy, owned by the
    /// service role; `per_org` rows seeded for each of `orgs` organizations (org(1)..=org(orgs)).
    pub async fn with_items(self, orgs: u128, per_org: u32) -> Self {
        let ddl = r#"
            CREATE TABLE items (id bigserial PRIMARY KEY, org_id uuid NOT NULL, body text NOT NULL);
            ALTER TABLE items OWNER TO bliss_app;
            ALTER TABLE items ENABLE ROW LEVEL SECURITY;
            ALTER TABLE items FORCE ROW LEVEL SECURITY;
            CREATE POLICY org_isolation ON items
              USING (org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                     OR current_setting('app.bypass_rls', true) = 'on')
              WITH CHECK (org_id = NULLIF(current_setting('app.org_id', true), '')::uuid
                     OR current_setting('app.bypass_rls', true) = 'on');
            GRANT USAGE ON SEQUENCE items_id_seq TO bliss_app;
        "#;
        sqlx::raw_sql(ddl).execute(&self.admin).await.unwrap();
        for o in 1..=orgs {
            for i in 0..per_org {
                sqlx::query("INSERT INTO items (org_id, body) VALUES ($1, $2)")
                    .bind(Uuid::from_u128(o))
                    .bind(format!("org{o}-row{i}"))
                    .execute(&self.admin)
                    .await
                    .unwrap();
            }
        }
        self
    }

    /// Ground truth, as a superuser: how many rows exist in total.
    pub async fn total_items(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM items")
            .fetch_one(&self.admin)
            .await
            .unwrap()
    }
}
