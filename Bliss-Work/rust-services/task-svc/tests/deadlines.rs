//! Deadline sweeper against real PostgreSQL (FORCE RLS, non-BYPASSRLS app role, system scope).
//! Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use bliss_db::system::SystemPurpose;
use bliss_db::{OrgId, Tenant};
use common::{Harness, harness};
use serde_json::Value;
use task_svc::deadlines::{SWEEP_BATCH, sweep_due_deadlines};
use uuid::Uuid;

struct Task {
    org: Uuid,
    id: Uuid,
    assignees: Vec<(Uuid, &'static str)>,
}

/// A task whose deadline is `past` (a minute ago) or still in the future, with the given rows.
async fn task(h: &Harness, org: Uuid, rows: &[(Uuid, &'static str)], past: bool) -> Task {
    let id = Uuid::now_v7();
    let sender = Uuid::now_v7();
    let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
    sqlx::query(
        "INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc, deadline_at) \
         VALUES ($1, $2, $3, $4, $5, CASE WHEN $6 THEN now() - interval '1 minute' \
                                         ELSE now() + interval '1 day' END)",
    )
    .bind(id)
    .bind(org)
    .bind(sender)
    .bind(vec![1_u8])
    .bind(vec![2_u8])
    .bind(past)
    .execute(tx.conn())
    .await
    .unwrap();
    for (assignee, status) in rows {
        sqlx::query(
            "INSERT INTO task_assignees (task_id, org_id, assignee_id, status, status_version) \
             VALUES ($1, $2, $3, CAST($4 AS assignee_status), 1)",
        )
        .bind(id)
        .bind(org)
        .bind(assignee)
        .bind(*status)
        .execute(tx.conn())
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    Task {
        org,
        id,
        assignees: rows.to_vec(),
    }
}

async fn statuses(h: &Harness, t: &Task) -> Vec<(Uuid, String, i32)> {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let mut rows = sqlx::query_as::<_, (Uuid, String, i32)>(
        "SELECT assignee_id, status::text, status_version FROM task_assignees WHERE task_id = $1",
    )
    .bind(t.id)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    rows.sort();
    rows
}

async fn swept(h: &Harness, t: &Task) -> bool {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let swept = sqlx::query_scalar::<_, bool>(
        "SELECT deadline_swept_at IS NOT NULL FROM tasks WHERE id = $1",
    )
    .bind(t.id)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    swept
}

async fn missed_events(h: &Harness, t: &Task) -> Vec<Value> {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT kafka_key, payload::text FROM outbox \
         WHERE topic = 'task.events.v1' AND payload->>'type' = 'task.missed' \
           AND payload->>'taskId' = $1::text",
    )
    .bind(t.id)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    rows.into_iter()
        .map(|(key, payload)| {
            assert_eq!(key, t.id.to_string());
            serde_json::from_str(&payload).unwrap()
        })
        .collect()
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn only_open_assignments_of_past_deadline_tasks_are_missed_once() {
    let h = harness().await;
    let org = Uuid::now_v7();
    let (a, b, c, d) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let due = task(
        &h,
        org,
        &[
            (a, "SENT"),
            (b, "ACKNOWLEDGED"),
            (c, "COMPLETED"),
            (d, "LEFT"),
        ],
        true,
    )
    .await;
    let future = task(&h, org, &[(a, "SENT")], false).await;
    let nobody_left = task(&h, org, &[(c, "COMPLETED")], true).await;

    // Other tests' tasks may also be due in the shared database; sweep until nothing is left.
    let mut guard = 0;
    while sweep_due_deadlines(&h.app, &[], SWEEP_BATCH).await.unwrap() > 0 {
        guard += 1;
        assert!(guard < 100, "the sweeper must drain");
    }

    let rows = statuses(&h, &due).await;
    let status_of = |who: Uuid| rows.iter().find(|r| r.0 == who).unwrap().clone();
    assert_eq!((status_of(a).1.as_str(), status_of(a).2), ("MISSED", 2));
    assert_eq!((status_of(b).1.as_str(), status_of(b).2), ("MISSED", 2));
    assert_eq!(
        (status_of(c).1.as_str(), status_of(c).2),
        ("COMPLETED", 1),
        "terminal rows are never touched"
    );
    assert_eq!((status_of(d).1.as_str(), status_of(d).2), ("LEFT", 1));
    assert!(swept(&h, &due).await);
    let events = missed_events(&h, &due).await;
    assert_eq!(events.len(), 2, "one task.missed per missed assignment");
    for event in &events {
        assert_eq!(event["orgId"], org.to_string());
        assert_eq!(event["statusVersion"], 2);
    }

    // A task whose deadline has not passed is untouched; one with nobody left is just retired.
    assert_eq!(statuses(&h, &future).await[0].1, "SENT");
    assert!(!swept(&h, &future).await);
    assert!(swept(&h, &nobody_left).await);
    assert!(missed_events(&h, &nobody_left).await.is_empty());

    // Idempotent: another pass finds nothing and emits nothing more.
    assert_eq!(
        sweep_due_deadlines(&h.app, &[], SWEEP_BATCH).await.unwrap(),
        0
    );
    assert_eq!(missed_events(&h, &due).await.len(), 2);
    assert_eq!(due.assignees.len(), 4);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_suspended_organization_is_skipped_until_it_renews() {
    let h = harness().await;
    let (suspended_org, active_org) = (Uuid::now_v7(), Uuid::now_v7());
    let who = Uuid::now_v7();
    let held = task(&h, suspended_org, &[(who, "SENT")], true).await;
    let running = task(&h, active_org, &[(who, "SENT")], true).await;

    let mut guard = 0;
    while sweep_due_deadlines(&h.app, &[suspended_org], SWEEP_BATCH)
        .await
        .unwrap()
        > 0
    {
        guard += 1;
        assert!(guard < 100);
    }
    assert_eq!(
        statuses(&h, &held).await[0].1,
        "SENT",
        "no missed notice while suspended"
    );
    assert!(!swept(&h, &held).await);
    assert_eq!(statuses(&h, &running).await[0].1, "MISSED");

    // Renewed: the next pass picks the held task up.
    while sweep_due_deadlines(&h.app, &[], SWEEP_BATCH).await.unwrap() > 0 {}
    assert_eq!(statuses(&h, &held).await[0].1, "MISSED");
    assert_eq!(held.org, suspended_org);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn concurrent_sweepers_split_the_work_without_double_processing() {
    let h = harness().await;
    let org = Uuid::now_v7();
    let mut tasks = Vec::new();
    for _ in 0..6 {
        tasks.push(
            task(
                &h,
                org,
                &[(Uuid::now_v7(), "SENT"), (Uuid::now_v7(), "ACKNOWLEDGED")],
                true,
            )
            .await,
        );
    }
    // Small batches and four racing sweepers over the same backlog.
    let sweep = || async {
        let mut total = 0;
        loop {
            let claimed = sweep_due_deadlines(&h.app, &[], 2).await.unwrap();
            if claimed == 0 {
                break;
            }
            total += claimed;
        }
        total
    };
    let (w, x, y, z) = tokio::join!(sweep(), sweep(), sweep(), sweep());
    assert!(w + x + y + z >= 6, "every due task is claimed");
    for t in &tasks {
        assert!(swept(&h, t).await);
        assert_eq!(
            missed_events(&h, t).await.len(),
            2,
            "SKIP LOCKED: each assignment is missed exactly once"
        );
        for row in statuses(&h, t).await {
            assert_eq!((row.1.as_str(), row.2), ("MISSED", 2));
        }
    }
}
