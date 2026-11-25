#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig, OrgId, Tenant};
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn real_postgres_credentials_and_connections_force_tenant_isolation() {
    let admin_url = std::env::var("BLISS_TEST_INTEGRATIONS_ADMIN_URL").expect("admin DSN");
    let app_url = std::env::var("BLISS_TEST_INTEGRATIONS_APP_URL").expect("app DSN");
    assert!(admin_url.contains("integrations-test"));
    assert!(app_url.contains("integrations-test"));

    let mut admin_config = DbConfig::new("integrations-svc-test-admin", admin_url);
    admin_config.privileged_role = PrivilegedRolePolicy::Warn;
    let admin = Db::connect(&admin_config).await.unwrap();
    bliss_db::migrate::run(&admin, Path::new("/services/integrations-svc/migrations"))
        .await
        .unwrap();
    {
        let mut tx = admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        sqlx::query("GRANT USAGE ON SCHEMA public TO integrations_app_test")
            .execute(tx.conn())
            .await
            .unwrap();
        sqlx::query(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO integrations_app_test",
        )
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    let app = Db::connect(&DbConfig::new("integrations-svc-test-app", app_url))
        .await
        .unwrap();

    let org_a = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
    let org_b = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
    let owner = Uuid::parse_str("33333333-3333-4333-8333-333333333333").unwrap();
    {
        let mut tx = admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO provider_app_credentials \
             (id, org_id, vendor, client_id_enc, client_secret_enc, created_by) \
             VALUES ($1, $2, 'google', $3, $4, $5)",
        )
        .bind(Uuid::now_v7())
        .bind(org_a)
        .bind([1u8, 2, 3].to_vec())
        .bind([4u8, 5, 6].to_vec())
        .bind(owner)
        .execute(tx.conn())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO integration_connections \
             (id, org_id, owner_user_id, scope_kind, provider, status, display_label) \
             VALUES ($1, $2, $3, 'user', 'gmail', 'connected', 'A')",
        )
        .bind(Uuid::now_v7())
        .bind(org_a)
        .bind(owner)
        .execute(tx.conn())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO provider_app_credentials \
             (id, org_id, vendor, client_id_enc, client_secret_enc, created_by) \
             VALUES ($1, $2, 'google', $3, $4, $5)",
        )
        .bind(Uuid::now_v7())
        .bind(org_b)
        .bind([7u8, 8, 9].to_vec())
        .bind([6u8, 5, 4].to_vec())
        .bind(owner)
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    let mut tenant_a = app.begin(Tenant::new(OrgId::new(org_a))).await.unwrap();
    let credentials_a: i64 = sqlx::query_scalar("SELECT count(*) FROM provider_app_credentials")
        .fetch_one(tenant_a.conn())
        .await
        .unwrap();
    let connections_a: i64 = sqlx::query_scalar("SELECT count(*) FROM integration_connections")
        .fetch_one(tenant_a.conn())
        .await
        .unwrap();
    assert_eq!(credentials_a, 1);
    assert_eq!(connections_a, 1);
    tenant_a.commit().await.unwrap();

    let mut tenant_b = app.begin(Tenant::new(OrgId::new(org_b))).await.unwrap();
    let wrong_org_connections: i64 =
        sqlx::query_scalar("SELECT count(*) FROM integration_connections WHERE org_id = $1")
            .bind(org_a)
            .fetch_one(tenant_b.conn())
            .await
            .unwrap();
    assert_eq!(wrong_org_connections, 0);
    tenant_b.commit().await.unwrap();

    admin.close().await;
    app.close().await;
}
