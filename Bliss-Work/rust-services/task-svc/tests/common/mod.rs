//! Shared harness for the real-PostgreSQL integration tests: throwaway admin + non-BYPASSRLS app
//! databases with the legacy migrations applied, and the real `bliss-crypto` cryptor.
//!
//! STATUS: written without a compiler; never compiled or executed.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use bliss_auth::authenticate::Principal;
use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{BlindIndexKey, Cryptor, DEFAULT_CACHE_TTL, DevKekProvider};
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig};
use task_svc::app::TaskCryptor;
use uuid::Uuid;

pub struct Harness {
    pub admin: Db,
    pub app: Db,
    pub cryptor: TaskCryptor,
}

pub async fn harness() -> Harness {
    let admin_url = std::env::var("BLISS_TEST_TASK_ADMIN_URL")
        .expect("BLISS_TEST_TASK_ADMIN_URL must name throwaway PostgreSQL");
    let app_url = std::env::var("BLISS_TEST_TASK_APP_URL")
        .expect("BLISS_TEST_TASK_APP_URL must name throwaway PostgreSQL");
    assert!(
        admin_url.contains("task-test"),
        "isolated admin DSN required"
    );
    assert!(app_url.contains("task-test"), "isolated app DSN required");
    let mut admin_config = DbConfig::new("task-svc-test-admin", admin_url);
    admin_config.privileged_role = PrivilegedRolePolicy::Warn;
    let admin = Db::connect(&admin_config).await.expect("admin database");
    bliss_db::migrate::run(&admin, Path::new("/services/task-svc/migrations"))
        .await
        .expect("legacy task-svc migrations");
    {
        let mut tx = admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        sqlx::query("GRANT USAGE ON SCHEMA public TO task_app_test")
            .execute(tx.conn())
            .await
            .unwrap();
        sqlx::query(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO task_app_test",
        )
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    let app = Db::connect(&DbConfig::new("task-svc-test-app", app_url))
        .await
        .expect("non-BYPASSRLS app role");
    let cryptor = cryptor();
    Harness {
        admin,
        app,
        cryptor,
    }
}

pub fn principal(user: Uuid, org: Uuid, name: &str) -> Principal {
    Principal {
        user_id: user.to_string(),
        org_id: org.to_string(),
        roles: vec!["member".to_owned()],
        username: name.to_owned(),
        session_id: None,
    }
}

/// An equivalent cryptor over the shared test key material (the consumer takes it by `Arc`).
pub fn cryptor() -> TaskCryptor {
    let kek = DevKekProvider::new("task-test-passphrase", b"task-test-salt-0123456789", 1).unwrap();
    Cryptor::new(
        kek,
        PgDekStore,
        BlindIndexKey::from_secret("task-test-blind-index"),
        DEFAULT_CACHE_TTL,
    )
}
