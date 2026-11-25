//! A fresh database whose schema is task-svc's REAL migrations (so `org_keys` has the real
//! DDL, FORCE RLS policy and widened `key_version`), reached as the unprivileged service role.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use bliss_db::{Db, DbConfig};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

pub fn var(k: &str) -> String {
    std::env::var(k)
        .unwrap_or_else(|_| panic!("{k} is not set: run crates/bliss-db/tests/run-db-tests.sh"))
}

pub struct TestDb {
    pub host: String,
    pub name: String,
    /// SUPERUSER connection (bypasses RLS): seeding and ground truth only.
    pub admin: PgPool,
}

pub fn services_dir() -> PathBuf {
    [
        "/services".to_owned(),
        format!("{}/../../../services", env!("CARGO_MANIFEST_DIR")),
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.join("task-svc/migrations").is_dir())
    .expect("legacy services/ tree not visible (BLISS_MOUNT_SERVICES=1)")
}

pub async fn new_db() -> TestDb {
    let host = var("BLISS_TEST_PG_HOST");
    let pw = var("BLISS_TEST_ADMIN_PW");
    let name = format!("t_{}", Uuid::new_v4().simple());
    let opts = |db: &str| {
        PgConnectOptions::new()
            .host(&host)
            .username("postgres")
            .password(&pw)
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
    let t = TestDb { host, name, admin };
    let db = t.db(10).await;
    bliss_db::migrate::run(&db, &services_dir().join("task-svc/migrations"))
        .await
        .unwrap();
    db.close().await;
    t
}

impl TestDb {
    pub fn config(&self) -> DbConfig {
        DbConfig::new(
            "test-svc",
            format!(
                "postgres://bliss_app:{}@{}/{}",
                var("BLISS_TEST_APP_PW"),
                self.host,
                self.name
            ),
        )
    }

    /// A fresh pool, i.e. a fresh "replica".
    pub async fn db(&self, max: u32) -> Db {
        let mut c = self.config();
        c.max_connections = max;
        Db::connect(&c).await.unwrap()
    }
}
