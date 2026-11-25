//! Shared harness for the telemetry real-PostgreSQL tests: throwaway admin + non-BYPASSRLS app databases
//! with the legacy migrations applied, and the real `bliss-crypto` cryptor.
//!
//! STATUS: written without a compiler; never compiled or executed.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{BlindIndexKey, Cryptor, DEFAULT_CACHE_TTL, DevKekProvider};
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig};
use telemetry_svc::api::TelemetryCryptor;

pub struct Harness {
    pub admin: Db,
    pub app: Db,
    pub cryptor: TelemetryCryptor,
}

pub async fn harness() -> Harness {
    let admin_url = std::env::var("BLISS_TEST_TELEMETRY_ADMIN_URL").expect("admin DSN");
    let app_url = std::env::var("BLISS_TEST_TELEMETRY_APP_URL").expect("app DSN");
    assert!(admin_url.contains("telemetry-test") && app_url.contains("telemetry-test"));
    let mut admin_config = DbConfig::new("telemetry-svc-test-admin", admin_url);
    admin_config.privileged_role = PrivilegedRolePolicy::Warn;
    let admin = Db::connect(&admin_config).await.expect("admin database");
    bliss_db::migrate::run(&admin, Path::new("/services/telemetry-svc/migrations"))
        .await
        .expect("legacy telemetry-svc migrations");
    let mut tx = admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    sqlx::query("GRANT USAGE ON SCHEMA public TO telemetry_app_test")
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query(
        "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO telemetry_app_test",
    )
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let app = Db::connect(&DbConfig::new("telemetry-svc-test-app", app_url))
        .await
        .expect("app role");
    let kek =
        DevKekProvider::new("telemetry-test-passphrase", b"telemetry-test-salt-01234", 1).unwrap();
    let cryptor = Cryptor::new(
        kek,
        PgDekStore,
        BlindIndexKey::from_secret("telemetry-test-blind"),
        DEFAULT_CACHE_TTL,
    );
    Harness {
        admin,
        app,
        cryptor,
    }
}
