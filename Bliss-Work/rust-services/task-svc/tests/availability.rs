//! Availability roster against real PostgreSQL (FORCE RLS, non-BYPASSRLS app role).
//! Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use bliss_db::{OrgId, Tenant};
use common::{Harness, harness, principal};
use task_svc::availability::{availability_snapshot, hide_user, unhide_user};
use uuid::Uuid;

async fn give(h: &Harness, org: Uuid, sender: Uuid, assignee: Uuid, status: &str) {
    let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
    let task = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(task)
    .bind(org)
    .bind(sender)
    .bind(vec![1_u8])
    .bind(vec![2_u8])
    .execute(tx.conn())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO task_assignees (task_id, org_id, assignee_id, status) \
         VALUES ($1, $2, $3, CAST($4 AS assignee_status))",
    )
    .bind(task)
    .bind(org)
    .bind(assignee)
    .bind(status)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn counts_cover_only_open_statuses_and_never_cross_orgs() {
    let h = harness().await;
    let (org, other_org) = (Uuid::now_v7(), Uuid::now_v7());
    let (sender, busy, queued, done) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    give(&h, org, sender, busy, "ACKNOWLEDGED").await;
    give(&h, org, sender, busy, "ACKNOWLEDGED").await;
    give(&h, org, sender, busy, "SENT").await;
    give(&h, org, sender, queued, "SENT").await;
    give(&h, org, sender, done, "COMPLETED").await;
    give(&h, org, sender, done, "LEFT").await;
    give(
        &h,
        other_org,
        Uuid::now_v7(),
        Uuid::now_v7(),
        "ACKNOWLEDGED",
    )
    .await;

    let member = principal(Uuid::now_v7(), org, "member");
    let snapshot = availability_snapshot(&h.app, &member).await.unwrap();
    let mut counts: Vec<(String, i64, i64)> = snapshot
        .counts
        .iter()
        .map(|c| (c.user_id.clone(), c.acknowledged, c.pending))
        .collect();
    counts.sort();
    let mut expected = vec![(busy.to_string(), 2, 1), (queued.to_string(), 0, 1)];
    expected.sort();
    assert_eq!(
        counts, expected,
        "COMPLETED/LEFT rows and other orgs are absent"
    );
    assert!(!snapshot.can_manage, "members cannot manage the roster");
    assert!(snapshot.hidden_user_ids.is_empty());

    let mut admin = principal(Uuid::now_v7(), org, "admin");
    admin.roles = vec!["member".to_owned(), "org_admin".to_owned()];
    assert!(
        availability_snapshot(&h.app, &admin)
            .await
            .unwrap()
            .can_manage
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn hide_and_unhide_are_idempotent_and_scoped_to_the_org() {
    let h = harness().await;
    let (org, other_org) = (Uuid::now_v7(), Uuid::now_v7());
    let mut admin = principal(Uuid::now_v7(), org, "admin");
    admin.roles = vec!["org_admin".to_owned()];
    let target = Uuid::now_v7();

    hide_user(&h.app, &admin, target).await.unwrap();
    hide_user(&h.app, &admin, target).await.unwrap();
    let hidden = availability_snapshot(&h.app, &admin)
        .await
        .unwrap()
        .hidden_user_ids;
    assert_eq!(hidden, vec![target.to_string()], "a double hide is one row");

    let elsewhere = principal(Uuid::now_v7(), other_org, "other");
    assert!(
        availability_snapshot(&h.app, &elsewhere)
            .await
            .unwrap()
            .hidden_user_ids
            .is_empty(),
        "another org never sees (or shares) the hidden set"
    );
    unhide_user(&h.app, &elsewhere, target).await.unwrap();
    assert_eq!(
        availability_snapshot(&h.app, &admin)
            .await
            .unwrap()
            .hidden_user_ids
            .len(),
        1,
        "another org's unhide cannot restore this org's user"
    );

    unhide_user(&h.app, &admin, target).await.unwrap();
    unhide_user(&h.app, &admin, target).await.unwrap();
    assert!(
        availability_snapshot(&h.app, &admin)
            .await
            .unwrap()
            .hidden_user_ids
            .is_empty(),
        "unhide of a user who is not hidden is not an error"
    );
}
