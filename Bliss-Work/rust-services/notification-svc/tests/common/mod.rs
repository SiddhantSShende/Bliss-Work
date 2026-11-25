//! Harness for the real-PostgreSQL tests: a throwaway database with the LEGACY migrations applied and a
//! non-privileged application role.
//!
//! STATUS: written without a compiler; never compiled or executed.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig};
use notification_svc::consumer::Projector;
use notification_svc::orgadmins::OrgAdmins;
use notification_svc::repo::Repository;

pub struct Harness {
    pub admin: Db,
    pub repo: Repository,
}

impl Harness {
    pub fn projector(&self) -> Projector {
        Projector {
            repo: self.repo.clone(),
            admins: OrgAdmins::Disabled,
            push: None,
        }
    }

    /// `SELECT count(*)` as the admin role.
    pub async fn count(&self, sql: &str) -> i64 {
        let mut tx = self
            .admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        let n: i64 = sqlx::query_scalar(sql).fetch_one(tx.conn()).await.unwrap();
        tx.commit().await.unwrap();
        n
    }
}

pub async fn harness() -> Harness {
    let admin_url = std::env::var("BLISS_TEST_NOTIFICATION_ADMIN_URL")
        .expect("BLISS_TEST_NOTIFICATION_ADMIN_URL must name throwaway PostgreSQL");
    let app_url = std::env::var("BLISS_TEST_NOTIFICATION_APP_URL")
        .expect("BLISS_TEST_NOTIFICATION_APP_URL must name throwaway PostgreSQL");
    assert!(
        admin_url.contains("notification-test"),
        "isolated admin DSN required"
    );
    assert!(
        app_url.contains("notification-test"),
        "isolated app DSN required"
    );
    let mut admin_config = DbConfig::new("notification-svc-test-admin", admin_url);
    admin_config.privileged_role = PrivilegedRolePolicy::Warn;
    let admin = Db::connect(&admin_config).await.expect("admin database");
    bliss_db::migrate::run(
        &admin,
        Path::new("/services/notification-svc/internal/db/migrations"),
    )
    .await
    .expect("legacy notification-svc migrations");
    {
        let mut tx = admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        sqlx::query("GRANT USAGE ON SCHEMA public TO notification_app_test")
            .execute(tx.conn())
            .await
            .unwrap();
        sqlx::query("GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO notification_app_test")
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let app = Db::connect(&DbConfig::new("notification-svc-test-app", app_url))
        .await
        .expect("non-privileged app role");
    Harness {
        admin,
        repo: Repository::new(app),
    }
}
