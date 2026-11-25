//! Internal attribution and delete-by-title against real PostgreSQL (FORCE RLS, non-BYPASSRLS app
//! role) with the real cryptor. Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use bliss_db::system::SystemPurpose;
use bliss_db::{OrgId, Tenant};
use common::{Harness, harness};
use serde_json::Value;
use task_svc::internal::{AttributionRequest, allowed_tasks, delete_tasks_by_title};
use uuid::Uuid;

/// A task titled `title` by `sender`, with the given `(assignee, status)` rows.
async fn task(h: &Harness, org: Uuid, sender: Uuid, title: &str, rows: &[(Uuid, &str)]) -> Uuid {
    let id = Uuid::now_v7();
    let org_text = org.to_string();
    let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
    let title_enc = h
        .cryptor
        .encrypt(&mut tx, &org_text, Some(title))
        .await
        .unwrap();
    let description_enc = h
        .cryptor
        .encrypt(&mut tx, &org_text, Some("d"))
        .await
        .unwrap();
    sqlx::query("INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc) VALUES ($1, $2, $3, $4, $5)")
        .bind(id).bind(org).bind(sender).bind(title_enc).bind(description_enc)
        .execute(tx.conn()).await.unwrap();
    for (assignee, status) in rows {
        sqlx::query("INSERT INTO task_assignees (task_id, org_id, assignee_id, status) VALUES ($1, $2, $3, CAST($4 AS assignee_status))")
            .bind(id).bind(org).bind(assignee).bind(*status)
            .execute(tx.conn()).await.unwrap();
    }
    tx.commit().await.unwrap();
    id
}

async fn count(h: &Harness, sql: &str, id: Uuid) -> i64 {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let n = sqlx::query_scalar::<_, i64>(sql)
        .bind(id)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn attribution_allows_only_own_org_tasks_the_person_is_still_on() {
    let h = harness().await;
    let (org, other_org) = (Uuid::now_v7(), Uuid::now_v7());
    let (me, sender, stranger) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let mine_as_sender = task(&h, org, me, "t1", &[(stranger, "SENT")]).await;
    let mine_as_assignee = task(
        &h,
        org,
        sender,
        "t2",
        &[(me, "ACKNOWLEDGED"), (stranger, "SENT")],
    )
    .await;
    let missed = task(&h, org, sender, "t3", &[(me, "MISSED")]).await;
    let left = task(&h, org, sender, "t4", &[(me, "LEFT")]).await;
    let ignored = task(&h, org, sender, "t5", &[(me, "IGNORED")]).await;
    let unrelated = task(&h, org, sender, "t6", &[(stranger, "SENT")]).await;
    let foreign = task(&h, other_org, me, "t7", &[]).await;

    let ids = [
        mine_as_sender,
        mine_as_assignee,
        missed,
        left,
        ignored,
        unrelated,
        foreign,
        Uuid::now_v7(),
        mine_as_sender,
    ];
    let mut allowed = allowed_tasks(
        &h.app,
        &AttributionRequest {
            org_id: org,
            user_id: me,
            task_ids: ids.to_vec(),
        },
    )
    .await
    .unwrap();
    allowed.sort();
    let mut expected = vec![mine_as_sender, mine_as_assignee, missed];
    expected.sort();
    assert_eq!(
        allowed, expected,
        "left/ignored, unrelated, other-org and unknown ids are simply absent; repeats collapse"
    );

    // Asked as the other org, the first org's tasks are invisible (RLS), whoever the user is.
    let none = allowed_tasks(
        &h.app,
        &AttributionRequest {
            org_id: other_org,
            user_id: me,
            task_ids: vec![mine_as_sender, mine_as_assignee],
        },
    )
    .await
    .unwrap();
    assert!(none.is_empty());
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn delete_by_title_is_scoped_to_one_org_and_emits_one_event_per_assignee() {
    let h = harness().await;
    let (org, other_org) = (Uuid::now_v7(), Uuid::now_v7());
    let (sender, a, b) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let doomed = task(
        &h,
        org,
        sender,
        "Quarterly report",
        &[(a, "SENT"), (b, "COMPLETED")],
    )
    .await;
    let kept = task(&h, org, sender, "Something else", &[(a, "SENT")]).await;
    let other_orgs_same_title =
        task(&h, other_org, sender, "Quarterly report", &[(a, "SENT")]).await;

    let result = delete_tasks_by_title(
        &h.app,
        &h.cryptor,
        &org.to_string(),
        "Quarterly report",
        None,
    )
    .await
    .unwrap();
    assert_eq!(result["deleted_tasks"], 1);
    assert_eq!(result["deleted_assignees"], 2);
    assert_eq!(result["title"], "Quarterly report");
    assert_eq!(result["username"], Value::Null);

    assert_eq!(
        count(&h, "SELECT count(*) FROM tasks WHERE id = $1", doomed).await,
        0
    );
    assert_eq!(
        count(&h, "SELECT count(*) FROM tasks WHERE id = $1", kept).await,
        1
    );
    assert_eq!(
        count(
            &h,
            "SELECT count(*) FROM tasks WHERE id = $1",
            other_orgs_same_title
        )
        .await,
        1,
        "never across orgs"
    );
    assert_eq!(
        count(&h, "SELECT count(*) FROM outbox WHERE payload->>'type' = 'task.deleted' AND payload->>'taskId' = $1::text", doomed).await,
        2,
        "one task.deleted per deleted assignee"
    );

    // Nothing matches: a clean zero result, and nothing else is touched.
    let none = delete_tasks_by_title(&h.app, &h.cryptor, &org.to_string(), "No such title", None)
        .await
        .unwrap();
    assert_eq!(
        (
            none["deleted_tasks"].as_i64(),
            none["deleted_assignees"].as_i64()
        ),
        (Some(0), Some(0))
    );
    assert_eq!(
        count(&h, "SELECT count(*) FROM tasks WHERE id = $1", kept).await,
        1
    );

    // A malformed org id is an unhandled error (500) in the legacy service.
    assert_eq!(
        delete_tasks_by_title(&h.app, &h.cryptor, "not-a-uuid", "x", None)
            .await
            .unwrap_err()
            .status(),
        500
    );
}
