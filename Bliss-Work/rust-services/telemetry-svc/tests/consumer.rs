//! The Kafka consumer's batch semantics against real PostgreSQL (FORCE RLS, system scope) with the real
//! cryptor; messages are constructed in memory, so no broker is needed. A live-broker suite (rebalance,
//! outage, manual-commit round trip) is NOT written yet and remains outstanding.
//! Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use bliss_db::system::SystemPurpose;
use bliss_kafka::consumer::ReceivedMessage;
use common::{Harness, harness};
use serde_json::{Value, json};
use telemetry_svc::api::WriteLimits;
use telemetry_svc::consumer::{ConsumerDeps, process_messages};
use uuid::Uuid;

fn deps(h: &Harness) -> ConsumerDeps {
    // The cryptor is shared by Arc in the service; build a second instance with the same key material.
    let kek = bliss_crypto::DevKekProvider::new(
        "telemetry-test-passphrase",
        b"telemetry-test-salt-01234",
        1,
    )
    .unwrap();
    let cryptor = bliss_crypto::Cryptor::new(
        kek,
        bliss_crypto::pg::PgDekStore,
        bliss_crypto::BlindIndexKey::from_secret("telemetry-test-blind"),
        bliss_crypto::DEFAULT_CACHE_TTL,
    );
    ConsumerDeps {
        db: h.app.clone(),
        cryptor: Arc::new(cryptor),
        limits: WriteLimits {
            first_beat_max_credit_ms: 120_000,
            max_new_sessions_per_minute: 10,
            max_clock_skew_future_seconds: 300,
            max_clock_backdate_seconds: 86_400,
            partition_days_ahead: 30,
        },
    }
}

fn msg(offset: i64, event: &Value) -> ReceivedMessage {
    raw(offset, Some(event.to_string().into_bytes()))
}

fn raw(offset: i64, payload: Option<Vec<u8>>) -> ReceivedMessage {
    ReceivedMessage {
        topic: "task.events.v1".into(),
        partition: 0,
        offset,
        key: None,
        payload,
        headers: Vec::new(),
        timestamp: None,
    }
}

fn completed(org: Uuid, user: Uuid, event: Uuid, task: &str) -> Value {
    json!({"eventId": event.to_string(), "type": "task.completed", "orgId": org.to_string(),
           "assigneeId": user.to_string(), "taskId": task, "occurredAt": chrono::Utc::now().to_rfc3339()})
}

async fn count(h: &Harness, sql: &str, org: Uuid) -> i64 {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let n = sqlx::query_scalar::<_, i64>(sql)
        .bind(org)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn events_become_rows_once_even_when_redelivered_or_duplicated_in_a_fetch() {
    let h = harness().await;
    let d = deps(&h);
    let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let batch = vec![
        msg(0, &completed(org, user, a, "t1")),
        msg(1, &completed(org, user, a, "t1")), // a producer retry inside ONE fetch
        msg(2, &completed(org, user, b, "t2")),
        msg(
            3,
            &json!({"eventId": Uuid::now_v7().to_string(), "type": "notification.created", "orgId": org.to_string()}),
        ), // unmapped
        raw(4, Some(b"not json".to_vec())),
        raw(5, None),
        msg(
            6,
            &json!({"eventId": "poison", "type": "task.completed", "orgId": org.to_string(), "assigneeId": user.to_string()}),
        ),
    ];
    assert!(
        process_messages(&d, &batch).await,
        "skippable messages never fail the batch"
    );
    let sql = "SELECT count(*) FROM activity_events WHERE org_id = $1 AND source = 'server'";
    assert_eq!(
        count(&h, sql, org).await,
        2,
        "two distinct events, the duplicate and the junk skipped"
    );

    // The whole fetch redelivered (an uncommitted offset): nothing is written twice.
    assert!(process_messages(&d, &batch).await);
    assert_eq!(count(&h, sql, org).await, 2);
    assert_eq!(
        count(
            &h,
            "SELECT count(*) FROM consumed_events WHERE event_id = ANY(ARRAY[$1::uuid])",
            Uuid::nil()
        )
        .await,
        0
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn one_row_the_database_rejects_is_skipped_and_cannot_wedge_its_partition() {
    let h = harness().await;
    let d = deps(&h);
    let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
    let good = Uuid::now_v7();
    // A NUL byte in a text column is a permanent rejection (SQLSTATE 22021): retrying can never succeed.
    let bad = completed(org, user, Uuid::now_v7(), "bad\u{0}task");
    let batch = vec![msg(0, &completed(org, user, good, "ok")), msg(1, &bad)];
    assert!(
        process_messages(&d, &batch).await,
        "the offsets advance past the poison row"
    );
    assert_eq!(
        count(
            &h,
            "SELECT count(*) FROM activity_events WHERE org_id = $1",
            org
        )
        .await,
        1,
        "the good row landed; the rejected one was skipped"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn org_deleted_purges_after_the_rows_before_it_and_before_the_rows_after_it() {
    let h = harness().await;
    let d = deps(&h);
    let (org, other, user) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    // Before: a row for `org` and one for another org (which the purge must never touch).
    assert!(
        process_messages(
            &d,
            &[
                msg(0, &completed(org, user, Uuid::now_v7(), "t")),
                msg(1, &completed(other, user, Uuid::now_v7(), "t"))
            ]
        )
        .await
    );
    let deleted = json!({"eventId": Uuid::now_v7().to_string(), "type": "org.deleted", "orgId": org.to_string()});
    // One fetch: [row, org.deleted, row]. The purge flushes the first row, wipes the org, and the LAST row
    // (which belongs to the same org) is written after it.
    let batch = vec![
        msg(2, &completed(org, user, Uuid::now_v7(), "before")),
        msg(3, &deleted),
        msg(4, &completed(org, user, Uuid::now_v7(), "after")),
    ];
    assert!(process_messages(&d, &batch).await);
    let sql = "SELECT count(*) FROM activity_events WHERE org_id = $1";
    assert_eq!(
        count(&h, sql, org).await,
        1,
        "only the row that FOLLOWED the purge remains"
    );
    assert_eq!(
        count(&h, sql, other).await,
        1,
        "another org is never touched"
    );

    // A redelivered purge is a harmless no-op, and a non-UUID orgId is skipped rather than wedging the group.
    assert!(process_messages(&d, &[msg(5, &deleted)]).await);
    assert!(process_messages(&d, &[msg(6, &json!({"eventId": Uuid::now_v7().to_string(), "type": "org.deleted", "orgId": "nope"}))]).await);
}
