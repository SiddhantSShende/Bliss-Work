#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig, OrgId, Tenant};
use bliss_kafka::consumer::ReceivedMessage;
use serde_json::json;
use uuid::Uuid;

const MIGRATIONS: &str = "/services/sticky-svc/migrations";

async fn databases() -> (Db, Db) {
    let admin_url = std::env::var("BLISS_TEST_STICKY_ADMIN_URL")
        .expect("BLISS_TEST_STICKY_ADMIN_URL must target a throwaway Postgres");
    let app_url = std::env::var("BLISS_TEST_STICKY_APP_URL")
        .expect("BLISS_TEST_STICKY_APP_URL must target a throwaway Postgres");
    assert!(
        admin_url.contains("sticky-test"),
        "test DSN must name isolated test DB"
    );
    assert!(
        app_url.contains("sticky-test"),
        "test DSN must name isolated test DB"
    );
    let mut admin_config = DbConfig::new("sticky-svc-test-admin", admin_url);
    admin_config.privileged_role = PrivilegedRolePolicy::Warn;
    let admin = Db::connect(&admin_config).await.expect("test admin DB");
    bliss_db::migrate::run_with_lock_key(
        &admin,
        Path::new(MIGRATIONS),
        "taskboard:sticky:migrations",
    )
    .await
    .expect("apply unchanged legacy migrations");
    {
        let mut tx = admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .expect("admin system transaction");
        sqlx::query("GRANT USAGE ON SCHEMA public TO sticky_app_test")
            .execute(tx.conn())
            .await
            .expect("grant schema access");
        sqlx::query(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO sticky_app_test",
        )
        .execute(tx.conn())
        .await
        .expect("grant table access");
        sqlx::query("GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO sticky_app_test")
            .execute(tx.conn())
            .await
            .expect("grant sequence access");
        tx.commit().await.expect("commit test grants");
    }
    let app = Db::connect(&DbConfig::new("sticky-svc-test-app", app_url))
        .await
        .expect("non-BYPASSRLS app role");
    app.require_forced_rls(&["sticky_pins"])
        .await
        .expect("FORCE RLS remains active");
    (admin, app)
}

async fn clean(db: &Db) {
    let mut tx = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .expect("clean transaction");
    sqlx::query("DELETE FROM outbox")
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("DELETE FROM consumed_events")
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("DELETE FROM sticky_pins")
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

fn message(event: serde_json::Value) -> ReceivedMessage {
    ReceivedMessage {
        topic: "task.events.v1".to_owned(),
        partition: 0,
        offset: 0,
        key: None,
        payload: Some(event.to_string().into_bytes()),
        headers: Vec::new(),
        timestamp: None,
    }
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn real_postgres_migrations_rls_projection_dedup_and_outbox_transactions() {
    let (admin, app) = databases().await;
    clean(&admin).await;

    let org_a = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
    let org_b = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
    let assignee = Uuid::parse_str("33333333-3333-4333-8333-333333333333").unwrap();
    let sender = Uuid::parse_str("44444444-4444-4444-8444-444444444444").unwrap();
    let task_a = Uuid::new_v4();
    let task_b = Uuid::new_v4();
    let event_a = Uuid::now_v7();

    for (org, task) in [(org_a, task_a), (org_b, task_b)] {
        let event = json!({
            "type": "task.assigned",
            "eventId": Uuid::now_v7().to_string(),
            "orgId": org.to_string(),
            "taskId": task.to_string(),
            "assigneeId": assignee.to_string(),
            "senderId": sender.to_string(),
            "statusVersion": 0
        });
        sticky_svc::workers::process_message(&app, &message(event))
            .await
            .expect("project assignment");
    }
    let read_a = OrgId::new(org_a);
    let mut tenant = app.begin(Tenant::new(read_a)).await.unwrap();
    let visible: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sticky_pins WHERE assignee_id = $1 AND status = 'OPEN'",
    )
    .bind(assignee)
    .fetch_one(tenant.conn())
    .await
    .unwrap();
    assert_eq!(visible, 1, "tenant context must not expose another org");
    tenant.commit().await.unwrap();

    let terminal = json!({
        "type": "task.completed",
        "eventId": event_a.to_string(),
        "orgId": org_a.to_string(),
        "taskId": task_a.to_string(),
        "assigneeId": assignee.to_string(),
        "statusVersion": 2
    });
    sticky_svc::workers::process_message(&app, &message(terminal.clone()))
        .await
        .expect("close assignment");
    sticky_svc::workers::process_message(&app, &message(terminal))
        .await
        .expect("deduplicate event after redelivery");
    let mut tenant = app.begin(Tenant::new(read_a)).await.unwrap();
    let state: (String, String) = sqlx::query_as(
        "SELECT status, close_reason FROM sticky_pins WHERE org_id = $1 AND task_id = $2",
    )
    .bind(org_a)
    .bind(task_a)
    .fetch_one(tenant.conn())
    .await
    .unwrap();
    assert_eq!(state, ("CLOSED".to_owned(), "COMPLETED".to_owned()));
    tenant.commit().await.unwrap();

    let outbox_id = Uuid::now_v7();
    let kafka_key = assignee.to_string();
    let mut tx = app
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    bliss_outbox::OutboxTx::insert(
        tx.conn(),
        outbox_id,
        "task.events.v1",
        Some(&kafka_key),
        &json!({"type": "sticky.pin.changed"}),
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    let mut tx = app
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE id = $1")
        .bind(outbox_id)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(count, 0, "outbox insertion must share caller transaction");
    tx.commit().await.unwrap();

    let outbox_id = Uuid::now_v7();
    let mut tx = app
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    bliss_outbox::OutboxTx::insert(
        tx.conn(),
        outbox_id,
        "task.events.v1",
        Some(&kafka_key),
        &json!({"type": "sticky.pin.changed"}),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut first = app
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let mut second = app
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    assert!(
        bliss_outbox::OutboxTx::try_advisory_lock(first.conn(), "sticky-outbox-test")
            .await
            .unwrap()
    );
    assert!(
        !bliss_outbox::OutboxTx::try_advisory_lock(second.conn(), "sticky-outbox-test")
            .await
            .unwrap()
    );
    first.rollback().await.unwrap();
    assert!(
        bliss_outbox::OutboxTx::try_advisory_lock(second.conn(), "sticky-outbox-test")
            .await
            .unwrap()
    );
    let rows = bliss_outbox::OutboxTx::claim(second.conn(), 10)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        bliss_outbox::OutboxTx::pending_count(second.conn(), 10)
            .await
            .unwrap(),
        1
    );
    let published = bliss_outbox::OutboxTx::mark_published(second.conn(), &[outbox_id])
        .await
        .unwrap();
    assert_eq!(published, 1);
    assert_eq!(
        bliss_outbox::OutboxTx::pending_count(second.conn(), 10)
            .await
            .unwrap(),
        0
    );
    second.commit().await.unwrap();

    let old_outbox_id = Uuid::now_v7();
    let old_consumed_id = Uuid::now_v7();
    let mut tx = admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    bliss_outbox::OutboxTx::insert(
        tx.conn(),
        old_outbox_id,
        "task.events.v1",
        Some(&kafka_key),
        &json!({"type": "sticky.pin.changed"}),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE outbox SET published_at = now() - interval '8 days' WHERE id = $1")
        .bind(old_outbox_id)
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO consumed_events (event_id, consumed_at) \
         VALUES ($1, now() - interval '31 days')",
    )
    .bind(old_consumed_id)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    sticky_svc::maintenance::run(&admin, true)
        .await
        .expect("retention dry run");
    let mut tx = admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let old_outbox_count: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE id = $1")
        .bind(old_outbox_id)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    let old_consumed_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM consumed_events WHERE event_id = $1")
            .bind(old_consumed_id)
            .fetch_one(tx.conn())
            .await
            .unwrap();
    let before_prune = old_outbox_count + old_consumed_count;
    assert_eq!(before_prune, 2, "dry run must not mutate event tables");
    tx.commit().await.unwrap();
    sticky_svc::maintenance::run(&admin, false)
        .await
        .expect("bounded retention run");
    let mut tx = admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let after_prune: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM outbox WHERE id = $1) + \
         (SELECT count(*) FROM consumed_events WHERE event_id = $2)",
    )
    .bind(old_outbox_id)
    .bind(old_consumed_id)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert_eq!(after_prune, 0, "expired rows should be deleted");
    tx.commit().await.unwrap();

    clean(&admin).await;
    admin.close().await;
    app.close().await;
}
