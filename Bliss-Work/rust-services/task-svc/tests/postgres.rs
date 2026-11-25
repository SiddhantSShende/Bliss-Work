#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use bliss_auth::authenticate::Principal;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig, OrgId, Tenant};
use serde_json::Value;
use sqlx::Row;
use task_svc::app::{TaskAction, apply_task_transition};
use uuid::Uuid;

async fn databases() -> (Db, Db) {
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
    (admin, app)
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn real_postgres_projects_and_tasks_force_tenant_isolation() {
    let (admin, app) = databases().await;
    let org_a = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
    let org_b = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
    let creator = Uuid::parse_str("33333333-3333-4333-8333-333333333333").unwrap();
    let task_id = Uuid::now_v7();

    {
        let mut tx = admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO projects (id, org_id, name_enc, name_hash, created_by) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(Uuid::now_v7())
        .bind(org_a)
        .bind([1u8, 2, 3].to_vec())
        .bind([9u8; 32].to_vec())
        .bind(creator)
        .execute(tx.conn())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(task_id)
        .bind(org_a)
        .bind(creator)
        .bind([1u8, 2, 3].to_vec())
        .bind([4u8, 5, 6].to_vec())
        .execute(tx.conn())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO projects (id, org_id, name_enc, name_hash, created_by) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(Uuid::now_v7())
        .bind(org_b)
        .bind([4u8, 5, 6].to_vec())
        .bind([8u8; 32].to_vec())
        .bind(creator)
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    let mut tenant_a = app.begin(Tenant::new(OrgId::new(org_a))).await.unwrap();
    let projects_a: i64 = sqlx::query_scalar("SELECT count(*) FROM projects WHERE org_id = $1")
        .bind(org_a)
        .fetch_one(tenant_a.conn())
        .await
        .unwrap();
    let tasks_a: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE org_id = $1")
        .bind(org_a)
        .fetch_one(tenant_a.conn())
        .await
        .unwrap();
    assert_eq!(projects_a, 1);
    assert_eq!(tasks_a, 1);
    tenant_a.commit().await.unwrap();

    let mut tenant_b = app.begin(Tenant::new(OrgId::new(org_b))).await.unwrap();
    let no_cross_tenant_task: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tasks WHERE org_id = $1")
            .bind(org_a)
            .fetch_one(tenant_b.conn())
            .await
            .unwrap();
    assert_eq!(no_cross_tenant_task, 0, "RLS must hide another org's tasks");
    tenant_b.commit().await.unwrap();

    admin.close().await;
    app.close().await;
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn real_postgres_task_transitions_are_idempotent_and_outboxed_atomically() {
    let (admin, app) = databases().await;
    let org_id = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
    let other_org = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
    let sender_id = Uuid::parse_str("33333333-3333-4333-8333-333333333333").unwrap();
    let assignee_id = Uuid::parse_str("44444444-4444-4444-8444-444444444444").unwrap();
    let task_ids = [
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    ];

    {
        let mut tx = admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO user_projection (user_id, org_id, username, display_name) \
             VALUES ($1, $2, 'assignee', 'Assignee')",
        )
        .bind(assignee_id)
        .bind(org_id)
        .execute(tx.conn())
        .await
        .unwrap();
        for task_id in task_ids {
            sqlx::query(
                "INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc) \
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(task_id)
            .bind(org_id)
            .bind(sender_id)
            .bind(vec![1_u8, 2, 3])
            .bind(vec![4_u8, 5, 6])
            .execute(tx.conn())
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO task_assignees (task_id, org_id, assignee_id, status) \
                 VALUES ($1, $2, $3, 'SENT')",
            )
            .bind(task_id)
            .bind(org_id)
            .bind(assignee_id)
            .execute(tx.conn())
            .await
            .unwrap();
        }
        sqlx::query("UPDATE tasks SET deadline_at = now() - interval '1 minute' WHERE id = $1")
            .bind(task_ids[3])
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    let principal = Principal {
        user_id: assignee_id.to_string(),
        org_id: org_id.to_string(),
        roles: vec!["member".to_owned()],
        username: "assignee".to_owned(),
        session_id: None,
    };

    let acknowledged =
        apply_task_transition(&app, &principal, task_ids[0], TaskAction::Acknowledge)
            .await
            .unwrap();
    assert_eq!(acknowledged.status, "ACKNOWLEDGED");
    assert_eq!(acknowledged.status_version, 1);
    let repeated_ack =
        apply_task_transition(&app, &principal, task_ids[0], TaskAction::Acknowledge)
            .await
            .unwrap();
    assert_eq!(repeated_ack.status, "ACKNOWLEDGED");
    assert_eq!(repeated_ack.status_version, 1);
    let completed = apply_task_transition(&app, &principal, task_ids[0], TaskAction::Complete)
        .await
        .unwrap();
    assert_eq!(completed.status, "COMPLETED");
    assert_eq!(completed.status_version, 2);
    let stale_ack = apply_task_transition(&app, &principal, task_ids[0], TaskAction::Acknowledge)
        .await
        .unwrap_err();
    assert_eq!(stale_ack.status(), 409);

    let ignored = apply_task_transition(&app, &principal, task_ids[1], TaskAction::Ignore)
        .await
        .unwrap();
    assert_eq!(ignored.status, "IGNORED");
    assert_eq!(ignored.status_version, 1);
    let repeated_ignore = apply_task_transition(&app, &principal, task_ids[1], TaskAction::Ignore)
        .await
        .unwrap();
    assert_eq!(repeated_ignore.status_version, 1);
    let acknowledge_ignored =
        apply_task_transition(&app, &principal, task_ids[1], TaskAction::Acknowledge)
            .await
            .unwrap_err();
    assert_eq!(acknowledge_ignored.status(), 409);

    let acknowledged_for_leave =
        apply_task_transition(&app, &principal, task_ids[2], TaskAction::Acknowledge)
            .await
            .unwrap();
    assert_eq!(acknowledged_for_leave.status, "ACKNOWLEDGED");
    let left = apply_task_transition(&app, &principal, task_ids[2], TaskAction::Leave)
        .await
        .unwrap();
    assert_eq!(left.status, "LEFT");
    assert_eq!(left.status_version, 2);

    let expired = apply_task_transition(&app, &principal, task_ids[3], TaskAction::Acknowledge)
        .await
        .unwrap_err();
    assert_eq!(expired.status(), 409);
    let expired_retry =
        apply_task_transition(&app, &principal, task_ids[3], TaskAction::Acknowledge)
            .await
            .unwrap_err();
    assert_eq!(expired_retry.status(), 409);

    let wrong_org_principal = Principal {
        org_id: other_org.to_string(),
        ..principal.clone()
    };
    let cross_org = apply_task_transition(
        &app,
        &wrong_org_principal,
        task_ids[0],
        TaskAction::Acknowledge,
    )
    .await
    .unwrap_err();
    assert_eq!(cross_org.status(), 404);

    let mut tx = admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let states = sqlx::query(
        "SELECT task_id, status::text AS status, status_version \
         FROM task_assignees WHERE task_id = ANY($1)",
    )
    .bind(task_ids.as_slice())
    .fetch_all(tx.conn())
    .await
    .unwrap();
    let state_by_task: std::collections::HashMap<Uuid, (String, i32)> = states
        .into_iter()
        .map(|row| {
            (
                row.try_get("task_id").unwrap(),
                (
                    row.try_get("status").unwrap(),
                    row.try_get("status_version").unwrap(),
                ),
            )
        })
        .collect();
    assert_eq!(
        state_by_task.get(&task_ids[0]),
        Some(&("COMPLETED".to_owned(), 2))
    );
    assert_eq!(
        state_by_task.get(&task_ids[1]),
        Some(&("IGNORED".to_owned(), 1))
    );
    assert_eq!(
        state_by_task.get(&task_ids[2]),
        Some(&("LEFT".to_owned(), 2))
    );
    assert_eq!(
        state_by_task.get(&task_ids[3]),
        Some(&("MISSED".to_owned(), 1))
    );
    let deadline_swept: bool =
        sqlx::query_scalar("SELECT deadline_swept_at IS NOT NULL FROM tasks WHERE id = $1")
            .bind(task_ids[3])
            .fetch_one(tx.conn())
            .await
            .unwrap();
    assert!(deadline_swept);

    let events = sqlx::query(
        "SELECT kafka_key, payload FROM outbox WHERE kafka_key = ANY($1) ORDER BY created_at, id",
    )
    .bind(task_ids.iter().map(Uuid::to_string).collect::<Vec<_>>())
    .fetch_all(tx.conn())
    .await
    .unwrap();
    assert_eq!(
        events.len(),
        6,
        "replays and conflicts must not enqueue events"
    );
    let event_types: Vec<(String, String)> = events
        .into_iter()
        .map(|row| {
            let key: String = row.try_get("kafka_key").unwrap();
            let payload: Value = row.try_get("payload").unwrap();
            assert_eq!(payload["orgId"], org_id.to_string());
            assert_eq!(payload["assigneeId"], assignee_id.to_string());
            assert_eq!(payload["assigneeUsername"], "assignee");
            assert!(
                payload["occurredAt"]
                    .as_str()
                    .is_some_and(|value| value.ends_with('Z'))
            );
            (key, payload["type"].as_str().unwrap().to_owned())
        })
        .collect();
    assert_eq!(
        event_types,
        vec![
            (task_ids[0].to_string(), "task.acknowledged".to_owned()),
            (task_ids[0].to_string(), "task.completed".to_owned()),
            (task_ids[1].to_string(), "task.ignored".to_owned()),
            (task_ids[2].to_string(), "task.acknowledged".to_owned()),
            (task_ids[2].to_string(), "task.left".to_owned()),
            (task_ids[3].to_string(), "task.missed".to_owned()),
        ]
    );
    tx.commit().await.unwrap();

    admin.close().await;
    app.close().await;
}
