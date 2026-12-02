//! Kafka-consumer handlers and org purge against real PostgreSQL (FORCE RLS, non-BYPASSRLS app role,
//! system scope). No broker: the handlers are driven with decoded events, and the retry ledger through
//! `process_messages`. Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::HashMap;
use std::sync::Arc;

use bliss_db::{OrgId, Tenant};
use bliss_kafka::consumer::ReceivedMessage;
use common::{Harness, harness};
use serde_json::{Value, json};
use task_svc::consumer::{ConsumerDeps, Outcome, handle, process_messages};
use task_svc::purge::{PURGE_TABLES, purge_org};
use uuid::Uuid;

fn deps(h: &Harness) -> ConsumerDeps {
    // The harness owns its cryptor by value; the consumer shares it by Arc, so build an equivalent one.
    ConsumerDeps {
        db: h.app.clone(),
        cryptor: Arc::new(common::cryptor()),
    }
}

fn user_created(event: Uuid, org: Uuid, user: Uuid, name: &str, at: &str) -> Value {
    json!({"eventId": event.to_string(), "orgId": org.to_string(), "userId": user.to_string(),
           "type": "user.created", "username": name, "displayName": name, "occurredAt": at})
}

async fn projection(h: &Harness, org: Uuid, user: Uuid) -> Option<(String, bool)> {
    let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
    let row: Option<(String, bool)> =
        sqlx::query_as("SELECT username, active FROM user_projection WHERE user_id = $1")
            .bind(user)
            .fetch_optional(tx.conn())
            .await
            .unwrap();
    tx.commit().await.unwrap();
    row
}

fn message(offset: i64, event: &Value) -> ReceivedMessage {
    ReceivedMessage {
        topic: "auth.events".to_owned(),
        partition: 0,
        offset,
        key: None,
        payload: Some(serde_json::to_vec(event).unwrap()),
        headers: Vec::new(),
        timestamp: None,
    }
}

#[tokio::test]
#[ignore = "requires throwaway PostgreSQL; run tests/run-postgres-tests.sh"]
async fn user_created_projects_once_and_is_deduplicated() {
    let h = harness().await;
    let (org, user, event) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let d = deps(&h);
    let created = user_created(event, org, user, "ada", "2026-11-20T10:00:00Z");
    handle(&d, &created).await.unwrap();
    assert_eq!(
        projection(&h, org, user).await,
        Some(("ada".to_owned(), true))
    );

    // Same event id again with different content: claimed already, so nothing changes.
    let replay = user_created(event, org, user, "changed", "2026-11-20T11:00:00Z");
    handle(&d, &replay).await.unwrap();
    assert_eq!(
        projection(&h, org, user).await,
        Some(("ada".to_owned(), true))
    );
}

#[tokio::test]
#[ignore = "requires throwaway PostgreSQL; run tests/run-postgres-tests.sh"]
async fn membership_changes_apply_only_when_newer_and_keep_the_row() {
    let h = harness().await;
    let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
    let d = deps(&h);
    handle(
        &d,
        &user_created(Uuid::now_v7(), org, user, "grace", "2026-11-20T10:00:00Z"),
    )
    .await
    .unwrap();

    let membership = |kind: &str, at: &str| {
        json!({"eventId": Uuid::now_v7().to_string(), "orgId": org.to_string(),
               "userId": user.to_string(), "type": kind, "occurredAt": at})
    };
    handle(&d, &membership("user.deactivated", "2026-11-20T12:00:00Z"))
        .await
        .unwrap();
    assert_eq!(
        projection(&h, org, user).await,
        Some(("grace".to_owned(), false))
    );
    // An older reactivation is ignored.
    handle(&d, &membership("user.reactivated", "2026-11-20T11:00:00Z"))
        .await
        .unwrap();
    assert_eq!(
        projection(&h, org, user).await,
        Some(("grace".to_owned(), false))
    );
    handle(&d, &membership("user.reactivated", "2026-11-20T13:00:00Z"))
        .await
        .unwrap();
    assert_eq!(
        projection(&h, org, user).await,
        Some(("grace".to_owned(), true))
    );
    handle(&d, &membership("user.removed", "2026-11-20T14:00:00Z"))
        .await
        .unwrap();
    assert_eq!(
        projection(&h, org, user).await,
        Some(("grace".to_owned(), false)),
        "removed keeps the row"
    );
}

#[tokio::test]
#[ignore = "requires throwaway PostgreSQL; run tests/run-postgres-tests.sh"]
async fn unknown_and_incomplete_events_are_safe_skips() {
    let h = harness().await;
    let d = deps(&h);
    handle(&d, &json!({"type": "something.else"}))
        .await
        .unwrap();
    handle(&d, &json!([1, 2])).await.unwrap();
    handle(
        &d,
        &json!({"type": "user.created", "eventId": "", "orgId": "x"}),
    )
    .await
    .unwrap();
    // A non-UUID id is a handler FAILURE (retried, then given up), not a skip.
    let bad = json!({"type": "user.created", "eventId": "nope", "orgId": Uuid::now_v7().to_string(),
                     "userId": Uuid::now_v7().to_string(), "occurredAt": "2026-11-20T10:00:00Z"});
    assert!(handle(&d, &bad).await.is_err());
}

#[tokio::test]
#[ignore = "requires throwaway PostgreSQL; run tests/run-postgres-tests.sh"]
async fn failing_message_is_retried_then_given_up_without_blocking_the_partition() {
    let h = harness().await;
    let d = deps(&h);
    let bad = json!({"type": "user.created", "eventId": "nope", "orgId": Uuid::now_v7().to_string(),
                     "userId": Uuid::now_v7().to_string(), "occurredAt": "2026-11-20T10:00:00Z"});
    let batch = [message(5, &bad)];
    let mut attempts = HashMap::new();
    for expected in 1..task_svc::consumer::MAX_HANDLER_ATTEMPTS {
        assert_eq!(
            process_messages(&d, &batch, &mut attempts).await,
            Outcome::Retry
        );
        assert_eq!(
            attempts.get(&("auth.events".to_owned(), 0, 5)),
            Some(&expected)
        );
    }
    assert_eq!(
        process_messages(&d, &batch, &mut attempts).await,
        Outcome::Commit,
        "8th failure gives up"
    );
    assert!(
        attempts.is_empty(),
        "the ledger holds only currently failing messages"
    );

    // Malformed JSON is skippable on the first delivery.
    let garbage = ReceivedMessage {
        payload: Some(b"{not json".to_vec()),
        ..message(6, &json!({}))
    };
    assert_eq!(
        process_messages(&d, &[garbage], &mut HashMap::new()).await,
        Outcome::Commit
    );
}

async fn seed_org(h: &Harness, org: Uuid) -> Uuid {
    let task = Uuid::now_v7();
    let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
    sqlx::query("INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc) VALUES ($1,$2,$3,$4,$5)")
        .bind(task).bind(org).bind(Uuid::now_v7()).bind(vec![1_u8]).bind(vec![2_u8])
        .execute(tx.conn()).await.unwrap();
    sqlx::query("INSERT INTO task_assignees (task_id, org_id, assignee_id, status) VALUES ($1,$2,$3,'SENT')")
        .bind(task).bind(org).bind(Uuid::now_v7()).execute(tx.conn()).await.unwrap();
    sqlx::query("INSERT INTO user_projection (user_id, org_id, username, display_name) VALUES ($1,$2,'u','u')")
        .bind(Uuid::now_v7()).bind(org).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    task
}

async fn count(h: &Harness, org: Uuid, table: &str) -> i64 {
    let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
    let n = sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE org_id = $1"))
        .bind(org)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

#[tokio::test]
#[ignore = "requires throwaway PostgreSQL; run tests/run-postgres-tests.sh"]
async fn org_purge_removes_only_the_named_org_and_is_idempotent() {
    let h = harness().await;
    let (gone, kept) = (Uuid::now_v7(), Uuid::now_v7());
    seed_org(&h, gone).await;
    seed_org(&h, kept).await;
    let cryptor = common::cryptor();

    let first = purge_org(&h.app, &cryptor, gone).await.unwrap();
    assert_eq!(first.get("tasks"), Some(&1));
    assert_eq!(first.get("task_assignees"), Some(&1));
    assert_eq!(first.get("user_projection"), Some(&1));
    for table in ["tasks", "task_assignees", "user_projection"] {
        assert_eq!(count(&h, gone, table).await, 0, "{table}");
        assert_eq!(
            count(&h, kept, table).await,
            1,
            "{table} of the other org is untouched"
        );
    }
    // Redelivery of org.deleted re-runs the purge over nothing.
    assert!(purge_org(&h.app, &cryptor, gone).await.unwrap().is_empty());
    assert_eq!(PURGE_TABLES.len(), 9);

    // And through the event path.
    handle(
        &deps(&h),
        &json!({"type": "org.deleted", "orgId": kept.to_string()}),
    )
    .await
    .unwrap();
    assert_eq!(count(&h, kept, "tasks").await, 0);
}

#[tokio::test]
#[ignore = "requires throwaway PostgreSQL; run tests/run-postgres-tests.sh"]
async fn channel_join_assigns_active_tasks_once_with_an_outbox_event() {
    let h = harness().await;
    let (org, channel, joiner, sender) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let cryptor = common::cryptor();
    let (active, missed, no_live) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    {
        let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
        let title = cryptor
            .encrypt(&mut tx, &org.to_string(), Some("Ship it"))
            .await
            .unwrap();
        let body = cryptor
            .encrypt(&mut tx, &org.to_string(), Some("now"))
            .await
            .unwrap();
        for (id, deadline, status) in [
            (active, "now() + interval '1 day'", "SENT"),
            (missed, "now() - interval '1 hour'", "SENT"),
            // Not "active": every assignee has finished. (`assignee_status` is SENT/IGNORED/ACKNOWLEDGED/COMPLETED/LEFT/MISSED;
            // "DONE" is not a value.)
            (no_live, "now() + interval '1 day'", "COMPLETED"),
        ] {
            sqlx::query(&format!(
                "INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc, channel_id, deadline_at) \
                 VALUES ($1,$2,$3,$4,$5,$6,{deadline})"
            ))
            .bind(id).bind(org).bind(sender).bind(title.clone()).bind(body.clone()).bind(channel)
            .execute(tx.conn()).await.unwrap();
            sqlx::query("INSERT INTO task_assignees (task_id, org_id, assignee_id, status) VALUES ($1,$2,$3,CAST($4 AS assignee_status))")
                .bind(id).bind(org).bind(Uuid::now_v7()).bind(status).execute(tx.conn()).await.unwrap();
        }
        tx.commit().await.unwrap();
    }
    let event = |id: Uuid| {
        json!({"eventId": id.to_string(), "orgId": org.to_string(), "type": "channel.member.joined",
                                  "channelId": channel.to_string(), "channelName": "general", "userId": joiner.to_string()})
    };
    let d = deps(&h);
    let first = Uuid::now_v7();
    handle(&d, &event(first)).await.unwrap();
    handle(&d, &event(first)).await.unwrap(); // duplicate delivery
    handle(&d, &event(Uuid::now_v7())).await.unwrap(); // new event, already an assignee

    let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
    let assigned: Vec<Uuid> =
        sqlx::query_scalar("SELECT task_id FROM task_assignees WHERE assignee_id = $1")
            .bind(joiner)
            .fetch_all(tx.conn())
            .await
            .unwrap();
    assert_eq!(assigned, vec![active], "only the live, undue task");
    tx.commit().await.unwrap();

    let mut sys = h
        .admin
        .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let payloads: Vec<(String, String)> =
        sqlx::query_as("SELECT topic, CAST(payload AS text) FROM outbox WHERE kafka_key = $1")
            .bind(active.to_string())
            .fetch_all(sys.conn())
            .await
            .unwrap();
    assert_eq!(
        payloads.len(),
        1,
        "one task.assigned event, not one per delivery"
    );
    let payload: Value = serde_json::from_str(&payloads[0].1).unwrap();
    assert_eq!(payloads[0].0, "task.events.v1");
    assert_eq!(payload["type"], "task.assigned");
    assert_eq!(payload["title"], "Ship it");
    assert_eq!(payload["channelId"], channel.to_string());
    assert_eq!(payload["channelName"], "general");
}
