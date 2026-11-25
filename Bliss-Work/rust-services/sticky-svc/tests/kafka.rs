#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::time::{Duration, Instant};

use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig};
use bliss_kafka::producer::{Message, Producer};
use bliss_kafka::security::SecurityConfig;
use serde_json::json;
use sqlx::Row;
use tokio::sync::watch;
use uuid::Uuid;

const TASK_TOPIC: &str = "task.events.v1";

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
    let mut admin_config = DbConfig::new("sticky-svc-kafka-test-admin", admin_url);
    admin_config.privileged_role = PrivilegedRolePolicy::Warn;
    let admin = Db::connect(&admin_config).await.expect("test admin DB");
    bliss_db::migrate::run_with_lock_key(
        &admin,
        Path::new("/services/sticky-svc/migrations"),
        "taskboard:sticky:migrations",
    )
    .await
    .expect("apply unchanged legacy migrations");
    let mut tx = admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .expect("test grants transaction");
    sqlx::query("GRANT USAGE ON SCHEMA public TO sticky_app_test")
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query(
        "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO sticky_app_test",
    )
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let app = Db::connect(&DbConfig::new("sticky-svc-kafka-test-app", app_url))
        .await
        .expect("least-privilege app role");
    app.require_forced_rls(&["sticky_pins"])
        .await
        .expect("FORCE RLS");
    (admin, app)
}

async fn clean(db: &Db, org: Uuid) {
    let mut tx = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    sqlx::query("DELETE FROM outbox")
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("DELETE FROM consumed_events")
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("DELETE FROM sticky_pins WHERE org_id = $1")
        .bind(org)
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn pin_state(db: &Db, org: Uuid, task: Uuid) -> Option<String> {
    let mut tx = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let state: Option<String> =
        sqlx::query_scalar("SELECT status FROM sticky_pins WHERE org_id = $1 AND task_id = $2")
            .bind(org)
            .bind(task)
            .fetch_optional(tx.conn())
            .await
            .unwrap();
    tx.commit().await.unwrap();
    state
}

async fn wait_for_pin(db: &Db, org: Uuid, task: Uuid, expected: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if pin_state(db, org, task).await.as_deref() == Some(expected) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {expected} pin"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
#[ignore = "requires isolated throwaway Postgres and Kafka; use tests/run-kafka-tests.sh"]
async fn real_kafka_consumer_projects_ordered_events_and_deduplicates() {
    let (admin, app) = databases().await;
    let org = Uuid::new_v4();
    let task = Uuid::new_v4();
    let assignee = Uuid::new_v4();
    let sender = Uuid::new_v4();
    clean(&admin, org).await;

    let brokers = vec![
        std::env::var("BLISS_TEST_STICKY_KAFKA")
            .expect("BLISS_TEST_STICKY_KAFKA must name a throwaway broker"),
    ];
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let consumer = sticky_svc::workers::spawn_consumer(
        app.clone(),
        brokers.clone(),
        SecurityConfig::plaintext(),
        shutdown_rx,
    );
    let (second_shutdown_tx, second_shutdown_rx) = watch::channel(false);
    let second_consumer = sticky_svc::workers::spawn_consumer(
        app.clone(),
        brokers.clone(),
        SecurityConfig::plaintext(),
        second_shutdown_rx,
    );
    tokio::time::sleep(Duration::from_secs(2)).await;

    let producer = Producer::new(brokers.clone(), TASK_TOPIC, SecurityConfig::plaintext())
        .client_id("sticky-svc-integration-test");
    let assignment_id = Uuid::now_v7();
    let assignment = json!({
        "type": "task.assigned",
        "eventId": assignment_id.to_string(),
        "orgId": org.to_string(),
        "taskId": task.to_string(),
        "assigneeId": assignee.to_string(),
        "senderId": sender.to_string(),
        "statusVersion": 0
    });
    producer
        .publish(&[Message {
            key: assignee.to_string().into_bytes(),
            value: assignment.to_string().into_bytes(),
        }])
        .await
        .expect("broker acknowledgement for assignment");
    producer
        .publish(&[Message {
            key: assignee.to_string().into_bytes(),
            value: assignment.to_string().into_bytes(),
        }])
        .await
        .expect("broker acknowledgement for duplicate assignment");
    wait_for_pin(&app, org, task, "OPEN").await;

    let completed_id = Uuid::now_v7();
    let completed = json!({
        "type": "task.completed",
        "eventId": completed_id.to_string(),
        "orgId": org.to_string(),
        "taskId": task.to_string(),
        "assigneeId": assignee.to_string(),
        "statusVersion": 2
    });
    producer
        .publish(&[Message {
            key: assignee.to_string().into_bytes(),
            value: completed.to_string().into_bytes(),
        }])
        .await
        .expect("broker acknowledgement for completion");
    wait_for_pin(&app, org, task, "CLOSED").await;

    let mut tx = app
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let consumed: i64 =
        sqlx::query_scalar("SELECT count(*) FROM consumed_events WHERE event_id = ANY($1)")
            .bind(vec![assignment_id, completed_id])
            .fetch_one(tx.conn())
            .await
            .unwrap();
    assert_eq!(consumed, 2, "each broker event must commit its dedup claim");
    let row = sqlx::query(
        "SELECT status, close_reason FROM sticky_pins WHERE org_id = $1 AND task_id = $2",
    )
    .bind(org)
    .bind(task)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert_eq!(
        (
            row.try_get::<String, _>(0).unwrap(),
            row.try_get::<String, _>(1).unwrap()
        ),
        ("CLOSED".to_owned(), "COMPLETED".to_owned())
    );
    tx.commit().await.unwrap();

    let mut outbox_tx = app
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let outbox_id = Uuid::now_v7();
    bliss_outbox::OutboxTx::insert(
        outbox_tx.conn(),
        outbox_id,
        TASK_TOPIC,
        Some(&assignee.to_string()),
        &json!({
            "type": "sticky.pin.changed",
            "eventId": Uuid::now_v7().to_string(),
            "orgId": org.to_string(),
            "assigneeId": assignee.to_string(),
            "taskId": task.to_string(),
            "pinState": "PINNED"
        }),
    )
    .await
    .unwrap();
    outbox_tx.commit().await.unwrap();
    let worker = sticky_svc::workers::OutboxWorker::new(
        app.clone(),
        brokers.clone(),
        SecurityConfig::plaintext(),
        bliss_outbox::OutboxConfig::new("taskboard:sticky:outbox-drain"),
        600,
    );
    let published = worker.drain_once().await.expect("real outbox publish");
    assert!(
        published >= 1,
        "real broker acknowledgement must publish one row"
    );
    let mut tx = app
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let published_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE id = $1 AND published_at IS NOT NULL",
    )
    .bind(outbox_id)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert_eq!(
        published_count, 1,
        "published_at only after broker acknowledgement"
    );
    tx.commit().await.unwrap();

    let _ = shutdown_tx.send(true);
    let _ = second_shutdown_tx.send(true);
    consumer.await.unwrap();
    second_consumer.await.unwrap();
    clean(&admin, org).await;
    admin.close().await;
    app.close().await;
}
