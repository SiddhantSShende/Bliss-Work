//! Task comment workflow against real PostgreSQL (FORCE RLS, non-BYPASSRLS app role) with the real
//! `bliss-crypto` cryptor. Run through `tests/run-postgres-tests.sh`; every test is `#[ignore]`d
//! otherwise because it needs a throwaway database.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use bliss_auth::authenticate::Principal;
use bliss_db::system::SystemPurpose;
use bliss_db::{OrgId, Tenant};
use common::{Harness, harness, principal};
use serde_json::Value;
use task_svc::comments::{TaskCommentPage, add_comment, comment_page};
use uuid::Uuid;

struct Fixture {
    org: Uuid,
    sender: Uuid,
    assignee: Uuid,
    outsider: Uuid,
    task: Uuid,
}

/// One org, one task (sender + one assignee) and one bystander in the same org.
async fn seed(h: &Harness) -> Fixture {
    let f = Fixture {
        org: Uuid::now_v7(),
        sender: Uuid::now_v7(),
        assignee: Uuid::now_v7(),
        outsider: Uuid::now_v7(),
        task: Uuid::now_v7(),
    };
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    for (user, name, display) in [
        (f.sender, "sender", "Sender Name"),
        (f.assignee, "assignee", "Assignee Name"),
    ] {
        sqlx::query(
            "INSERT INTO user_projection (user_id, org_id, username, display_name) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(user)
        .bind(f.org)
        .bind(name)
        .bind(display)
        .execute(tx.conn())
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(f.task)
    .bind(f.org)
    .bind(f.sender)
    .bind(vec![1_u8])
    .bind(vec![2_u8])
    .execute(tx.conn())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO task_assignees (task_id, org_id, assignee_id, status) \
         VALUES ($1, $2, $3, 'SENT')",
    )
    .bind(f.task)
    .bind(f.org)
    .bind(f.assignee)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    f
}

async fn page(
    h: &Harness,
    who: &Principal,
    task: Uuid,
    parent: Option<&str>,
    cursor: Option<&str>,
    limit: i64,
) -> Result<TaskCommentPage, bliss_error::ApiError> {
    comment_page(
        &h.app,
        &h.cryptor,
        who,
        &task.to_string(),
        parent,
        cursor,
        limit,
    )
    .await
}

async fn count_rows(h: &Harness, sql: &str, bind: Uuid) -> i64 {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let n = sqlx::query_scalar::<_, i64>(sql)
        .bind(bind)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn comments_are_encrypted_at_rest_and_paginate_newest_first_with_a_stable_cursor() {
    let h = harness().await;
    let f = seed(&h).await;
    let sender = principal(f.sender, f.org, "sender");
    let assignee = principal(f.assignee, f.org, "assignee");

    let mut posted = Vec::new();
    for n in 0..5 {
        let who = if n % 2 == 0 { &sender } else { &assignee };
        let dto = add_comment(
            &h.app,
            &h.cryptor,
            who,
            &f.task.to_string(),
            None,
            format!("secret comment {n}"),
        )
        .await
        .unwrap();
        assert_eq!(dto.body, format!("secret comment {n}"));
        assert_eq!(dto.reply_count, 0);
        assert_eq!(dto.parent_comment_id, None);
        assert!(
            dto.created_at.ends_with("+00:00"),
            "Python isoformat shape: {}",
            dto.created_at
        );
        posted.push(dto);
    }

    // The stored column is ciphertext, never the plaintext.
    let stored: Vec<u8> = {
        let mut tx = h
            .admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        let blob =
            sqlx::query_scalar::<_, Vec<u8>>("SELECT body_enc FROM task_comments WHERE id = $1")
                .bind(Uuid::parse_str(&posted[0].id).unwrap())
                .fetch_one(tx.conn())
                .await
                .unwrap();
        tx.commit().await.unwrap();
        blob
    };
    assert!(
        !stored
            .windows(b"secret comment".len())
            .any(|w| w == b"secret comment"),
        "body must be encrypted at rest"
    );

    // Default page size is 3, newest first; the cursor continues without gaps or repeats.
    let first = page(&h, &assignee, f.task, None, None, 3).await.unwrap();
    assert_eq!(first.comments.len(), 3);
    assert!(first.has_more);
    let ids: Vec<&str> = first.comments.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            posted[4].id.as_str(),
            posted[3].id.as_str(),
            posted[2].id.as_str()
        ]
    );
    assert_eq!(first.comments[0].author_display_name, "Sender Name");

    // A comment posted while the thread is open must not shift the page already loaded.
    add_comment(
        &h.app,
        &h.cryptor,
        &sender,
        &f.task.to_string(),
        None,
        "posted mid-scroll".to_owned(),
    )
    .await
    .unwrap();
    let cursor = first.next_cursor.clone().expect("next cursor");
    let second = page(&h, &assignee, f.task, None, Some(&cursor), 3)
        .await
        .unwrap();
    let ids: Vec<&str> = second.comments.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, [posted[1].id.as_str(), posted[0].id.as_str()]);
    assert!(!second.has_more);
    assert_eq!(second.next_cursor, None);

    // Ids come back as the same text a JSON client got when it posted them.
    assert_eq!(first.comments[0].task_id, f.task.to_string());
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn replies_are_oldest_first_counted_on_the_parent_and_limited_to_two_levels() {
    let h = harness().await;
    let f = seed(&h).await;
    let sender = principal(f.sender, f.org, "sender");
    let assignee = principal(f.assignee, f.org, "assignee");
    let task = f.task.to_string();

    let parent = add_comment(&h.app, &h.cryptor, &sender, &task, None, "root".to_owned())
        .await
        .unwrap();
    let mut replies = Vec::new();
    for n in 0..3 {
        let dto = add_comment(
            &h.app,
            &h.cryptor,
            &assignee,
            &task,
            Some(&parent.id),
            format!("reply {n}"),
        )
        .await
        .unwrap();
        assert_eq!(dto.parent_comment_id.as_deref(), Some(parent.id.as_str()));
        replies.push(dto);
    }

    let top = page(&h, &sender, f.task, None, None, 3).await.unwrap();
    assert_eq!(top.comments.len(), 1, "replies are not top-level comments");
    assert_eq!(top.comments[0].reply_count, 3);

    let first = page(&h, &sender, f.task, Some(&parent.id), None, 2)
        .await
        .unwrap();
    let bodies: Vec<&str> = first.comments.iter().map(|c| c.body.as_str()).collect();
    assert_eq!(bodies, ["reply 0", "reply 1"]);
    assert!(first.has_more);
    let rest = page(
        &h,
        &sender,
        f.task,
        Some(&parent.id),
        first.next_cursor.as_deref(),
        2,
    )
    .await
    .unwrap();
    assert_eq!(rest.comments.len(), 1);
    assert_eq!(rest.comments[0].body, "reply 2");
    assert!(!rest.has_more);

    // No third level: a reply cannot be replied to, and an unknown parent is a 404.
    for bad_parent in [replies[0].id.clone(), Uuid::now_v7().to_string()] {
        let error = add_comment(
            &h.app,
            &h.cryptor,
            &sender,
            &task,
            Some(&bad_parent),
            "nope".to_owned(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.status(), 404);
        assert_eq!(error.body("")["error"]["message"], "comment not found");
    }
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn non_participants_and_other_orgs_get_404_and_nothing_is_written() {
    let h = harness().await;
    let f = seed(&h).await;
    let other_org = Uuid::now_v7();
    let bystander = principal(f.outsider, f.org, "bystander");
    let foreign = principal(f.sender, other_org, "same-user-id-other-org");
    let task = f.task.to_string();

    for who in [&bystander, &foreign] {
        let read = page(&h, who, f.task, None, None, 3).await.unwrap_err();
        assert_eq!(read.status(), 404);
        assert_eq!(read.body("")["error"]["message"], "task not found");
        let write = add_comment(&h.app, &h.cryptor, who, &task, None, "intrusion".to_owned())
            .await
            .unwrap_err();
        assert_eq!(write.status(), 404);
    }
    // An unknown task id is indistinguishable from a forbidden one.
    let unknown = page(
        &h,
        &principal(f.sender, f.org, "sender"),
        Uuid::now_v7(),
        None,
        None,
        3,
    )
    .await
    .unwrap_err();
    assert_eq!(unknown.status(), 404);

    assert_eq!(
        count_rows(
            &h,
            "SELECT count(*) FROM task_comments WHERE task_id = $1",
            f.task
        )
        .await,
        0
    );
    assert_eq!(
        count_rows(
            &h,
            "SELECT count(*) FROM outbox WHERE payload->>'taskId' = $1::text",
            f.task
        )
        .await,
        0,
        "a refused comment must not enqueue an event"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn the_event_is_signal_only_sorted_and_written_atomically_with_the_comment() {
    let h = harness().await;
    let f = seed(&h).await;
    let sender = principal(f.sender, f.org, "sender");
    let task = f.task.to_string();

    let root = add_comment(
        &h.app,
        &h.cryptor,
        &sender,
        &task,
        None,
        "top secret text".to_owned(),
    )
    .await
    .unwrap();
    let reply = add_comment(
        &h.app,
        &h.cryptor,
        &principal(f.assignee, f.org, "assignee"),
        &task,
        Some(&root.id),
        "private reply".to_owned(),
    )
    .await
    .unwrap();
    // A rejected reply (unknown parent) leaves no comment and no event behind.
    add_comment(
        &h.app,
        &h.cryptor,
        &sender,
        &task,
        Some(&Uuid::now_v7().to_string()),
        "orphan".to_owned(),
    )
    .await
    .unwrap_err();

    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT kafka_key, payload::text FROM outbox \
         WHERE topic = 'task.events.v1' AND payload->>'type' = 'task.comment_created' \
           AND payload->>'taskId' = $1::text ORDER BY id",
    )
    .bind(f.task)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(rows.len(), 2, "exactly one event per committed comment");
    let mut members = vec![f.sender.to_string(), f.assignee.to_string()];
    members.sort();
    for ((key, payload), (comment, parent)) in rows.iter().zip([
        (&root.id, Value::Null),
        (&reply.id, Value::String(root.id.clone())),
    ]) {
        assert_eq!(
            key,
            &f.task.to_string(),
            "keyed by task id, like the legacy producer"
        );
        assert!(!payload.contains("secret") && !payload.contains("private"));
        let event: Value = serde_json::from_str(payload).unwrap();
        assert_eq!(event["type"], "task.comment_created");
        assert_eq!(event["orgId"], f.org.to_string());
        assert_eq!(event["commentId"], comment.as_str());
        assert_eq!(event["parentCommentId"], parent);
        assert!(event["authorId"].as_str().is_some());
        assert_eq!(event["members"], serde_json::json!(members));
        assert!(event["occurredAt"].as_str().unwrap().ends_with('Z'));
    }
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_bad_cursor_is_a_400_but_only_after_the_access_check() {
    let h = harness().await;
    let f = seed(&h).await;
    let participant = principal(f.assignee, f.org, "assignee");
    let bystander = principal(f.outsider, f.org, "bystander");

    let error = page(&h, &participant, f.task, None, Some("not-base64!!"), 3)
        .await
        .unwrap_err();
    assert_eq!(error.status(), 400);
    assert_eq!(error.body("")["error"]["message"], "invalid cursor");

    let hidden = page(&h, &bystander, f.task, None, Some("not-base64!!"), 3)
        .await
        .unwrap_err();
    assert_eq!(
        hidden.status(),
        404,
        "legacy order: 404 before the cursor is parsed"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn row_level_security_hides_comments_from_another_tenant_scope() {
    let h = harness().await;
    let f = seed(&h).await;
    add_comment(
        &h.app,
        &h.cryptor,
        &principal(f.sender, f.org, "sender"),
        &f.task.to_string(),
        None,
        "tenant data".to_owned(),
    )
    .await
    .unwrap();

    let mut other = h
        .app
        .begin(Tenant::new(OrgId::new(Uuid::now_v7())))
        .await
        .unwrap();
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM task_comments WHERE task_id = $1")
        .bind(f.task)
        .fetch_one(other.conn())
        .await
        .unwrap();
    assert_eq!(visible, 0, "FORCE RLS must hide another org's comments");
    other.commit().await.unwrap();
}
