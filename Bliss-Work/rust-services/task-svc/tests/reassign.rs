//! Reassignment against real PostgreSQL (FORCE RLS, non-BYPASSRLS app role), the real cryptor, and
//! a dead or in-process messaging-svc. Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use bliss_db::system::SystemPurpose;
use bliss_db::{OrgId, Tenant};
use common::{Harness, harness, principal};
use serde_json::{Value, json};
use task_svc::messaging::MessagingClient;
use task_svc::reassign::{reassign_one_member, reassign_whole_task};
use uuid::Uuid;

/// Nothing listens here: every channel sync fails with a transport error (503).
fn dead_messaging() -> MessagingClient {
    MessagingClient::new("http://127.0.0.1:1", "token").unwrap()
}

struct World {
    org: Uuid,
    sender: Uuid,
    task: Uuid,
    channel: Option<Uuid>,
}

/// One org, one task by `sender` with the given `(assignee, status)` rows. `title`/`description`
/// are really encrypted so the `task.assigned` payload can be checked against plaintext.
async fn world(
    h: &Harness,
    assignees: &[(Uuid, &str)],
    past_deadline: bool,
    with_channel: bool,
) -> World {
    let w = World {
        org: Uuid::now_v7(),
        sender: Uuid::now_v7(),
        task: Uuid::now_v7(),
        channel: with_channel.then(Uuid::now_v7),
    };
    let org_text = w.org.to_string();
    let mut tx = h.app.begin(Tenant::new(OrgId::new(w.org))).await.unwrap();
    let title = h
        .cryptor
        .encrypt(&mut tx, &org_text, Some("Quarterly report"))
        .await
        .unwrap();
    let description = h
        .cryptor
        .encrypt(&mut tx, &org_text, Some("Numbers for the board"))
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO user_projection (user_id, org_id, username, display_name) \
         VALUES ($1, $2, 'allocator', 'Allocator')",
    )
    .bind(w.sender)
    .bind(w.org)
    .execute(tx.conn())
    .await
    .unwrap();
    let project_id = Uuid::now_v7();
    if let Some(channel) = w.channel {
        sqlx::query(
            "INSERT INTO projects (id, org_id, name_enc, name_hash, channel_id, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(project_id)
        .bind(w.org)
        .bind(vec![1_u8])
        .bind(vec![7_u8; 32])
        .bind(channel)
        .bind(w.sender)
        .execute(tx.conn())
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc, project_id) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(w.task)
    .bind(w.org)
    .bind(w.sender)
    .bind(title)
    .bind(description)
    .bind(w.channel.map(|_| project_id))
    .execute(tx.conn())
    .await
    .unwrap();
    for (assignee, status) in assignees {
        sqlx::query(
            "INSERT INTO task_assignees \
               (task_id, org_id, assignee_id, status, status_version, completed_at, acknowledged_at, \
                review_enc, review_rating, reviewed_at) \
             VALUES ($1, $2, $3, CAST($4 AS assignee_status), 1, now(), now(), $5, 4, now())",
        )
        .bind(w.task)
        .bind(w.org)
        .bind(assignee)
        .bind(*status)
        .bind(vec![9_u8, 9, 9])
        .execute(tx.conn())
        .await
        .unwrap();
    }
    if past_deadline {
        sqlx::query("UPDATE tasks SET deadline_at = now() - interval '1 minute' WHERE id = $1")
            .bind(w.task)
            .execute(tx.conn())
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    w
}

struct Row {
    status: String,
    status_version: i32,
    reassign_count: i32,
    completed_at_set: bool,
    acknowledged_at_set: bool,
    review_rating: Option<i16>,
}

async fn row(h: &Harness, w: &World, assignee: Uuid) -> Row {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let r = sqlx::query_as::<_, (String, i32, i32, bool, bool, Option<i16>)>(
        "SELECT status::text, status_version, reassign_count, completed_at IS NOT NULL, \
                acknowledged_at IS NOT NULL, review_rating \
         FROM task_assignees WHERE task_id = $1 AND assignee_id = $2",
    )
    .bind(w.task)
    .bind(assignee)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Row {
        status: r.0,
        status_version: r.1,
        reassign_count: r.2,
        completed_at_set: r.3,
        acknowledged_at_set: r.4,
        review_rating: r.5,
    }
}

async fn assigned_events(h: &Harness, w: &World) -> Vec<Value> {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT kafka_key, payload::text FROM outbox \
         WHERE topic = 'task.events.v1' AND payload->>'type' = 'task.assigned' \
           AND payload->>'taskId' = $1::text ORDER BY id",
    )
    .bind(w.task)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    rows.into_iter()
        .map(|(key, payload)| {
            assert_eq!(key, w.task.to_string(), "events are keyed by task id");
            serde_json::from_str(&payload).unwrap()
        })
        .collect()
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn whole_task_reassign_reopens_only_completed_rows_and_keeps_reviews() {
    let h = harness().await;
    let (a, b, c) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let w = world(
        &h,
        &[(a, "COMPLETED"), (b, "COMPLETED"), (c, "LEFT")],
        false,
        false,
    )
    .await;
    let me = principal(w.sender, w.org, "allocator");

    let response = reassign_whole_task(
        &h.app,
        &h.cryptor,
        &dead_messaging(),
        &me,
        &w.task.to_string(),
    )
    .await
    .unwrap();
    let mut expected = vec![a.to_string(), b.to_string()];
    expected.sort();
    assert_eq!(
        response,
        json!({"taskId": w.task.to_string(), "reassignedUserIds": expected}),
        "sorted ids; no projectChannelSyncFailed without a project channel"
    );

    for who in [a, b] {
        let r = row(&h, &w, who).await;
        assert_eq!(r.status, "SENT");
        assert_eq!(r.status_version, 2, "counter only ever goes up");
        assert_eq!(r.reassign_count, 1);
        assert!(
            !r.completed_at_set && !r.acknowledged_at_set,
            "stamps cleared"
        );
        assert_eq!(
            r.review_rating,
            Some(4),
            "the allocator's review is left alone"
        );
    }
    let left = row(&h, &w, c).await;
    assert_eq!(
        (
            left.status.as_str(),
            left.status_version,
            left.reassign_count
        ),
        ("LEFT", 1, 0),
        "an individual outcome that is not the reopened one stands"
    );

    // One task.assigned per reopened row, carrying the DECRYPTED title/description and the member list.
    let events = assigned_events(&h, &w).await;
    assert_eq!(events.len(), 2);
    let mut members = vec![w.sender.to_string(), a.to_string(), b.to_string()];
    members.sort();
    for event in &events {
        assert_eq!(event["title"], "Quarterly report");
        assert_eq!(event["description"], "Numbers for the board");
        assert_eq!(event["senderUsername"], "allocator");
        assert_eq!(event["statusVersion"], 2);
        let mut got: Vec<String> = event["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.as_str().unwrap().to_owned())
            .collect();
        got.sort();
        assert_eq!(got, members);
        assert!(event.get("channelId").is_none());
    }

    // A second click finds the rows already SENT and is refused rather than reopening them twice.
    let again = reassign_whole_task(
        &h.app,
        &h.cryptor,
        &dead_messaging(),
        &me,
        &w.task.to_string(),
    )
    .await
    .unwrap_err();
    assert_eq!(again.status(), 409);
    assert_eq!(again.body("")["error"]["message"], "task is not completed");
    assert_eq!(assigned_events(&h, &w).await.len(), 2, "no new events");
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn whole_task_reassign_refusals_match_the_legacy_rules() {
    let h = harness().await;
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    #[allow(clippy::type_complexity, reason = "one-off table of test cases")]
    let cases: [(&[(Uuid, &str)], bool, u16, &str); 4] = [
        (
            &[(a, "LEFT"), (b, "IGNORED")],
            false,
            409,
            "task has nothing to reassign",
        ),
        (&[(a, "MISSED")], false, 409, "task has nothing to reassign"),
        (
            &[(a, "COMPLETED"), (b, "ACKNOWLEDGED")],
            false,
            409,
            "task is not completed",
        ),
        (
            &[(a, "COMPLETED")],
            true,
            409,
            "cannot reassign after the task's deadline",
        ),
    ];
    for (rows, past_deadline, status, message) in cases {
        let w = world(&h, rows, past_deadline, false).await;
        let error = reassign_whole_task(
            &h.app,
            &h.cryptor,
            &dead_messaging(),
            &principal(w.sender, w.org, "allocator"),
            &w.task.to_string(),
        )
        .await
        .unwrap_err();
        assert_eq!(
            (
                error.status(),
                error.body("")["error"]["message"].as_str().unwrap()
            ),
            (status, message)
        );
        assert!(
            assigned_events(&h, &w).await.is_empty(),
            "{message}: nothing written"
        );
    }

    // A unanimous LEFT task is handed back in full.
    let w = world(&h, &[(a, "LEFT"), (b, "LEFT")], false, false).await;
    let ok = reassign_whole_task(
        &h.app,
        &h.cryptor,
        &dead_messaging(),
        &principal(w.sender, w.org, "allocator"),
        &w.task.to_string(),
    )
    .await
    .unwrap();
    assert_eq!(ok["reassignedUserIds"].as_array().unwrap().len(), 2);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn only_the_allocator_in_the_same_org_can_reassign() {
    let h = harness().await;
    let a = Uuid::now_v7();
    let w = world(&h, &[(a, "COMPLETED")], false, false).await;
    let task = w.task.to_string();

    let assignee = reassign_whole_task(
        &h.app,
        &h.cryptor,
        &dead_messaging(),
        &principal(a, w.org, "a"),
        &task,
    )
    .await
    .unwrap_err();
    assert_eq!(assignee.status(), 403);
    assert_eq!(
        assignee.body("")["error"]["message"],
        "only the allocator can reassign a task"
    );

    // The allocator's user id in ANOTHER org sees no such task (RLS + org filter), never a 403.
    let foreign = reassign_whole_task(
        &h.app,
        &h.cryptor,
        &dead_messaging(),
        &principal(w.sender, Uuid::now_v7(), "allocator"),
        &task,
    )
    .await
    .unwrap_err();
    assert_eq!(foreign.status(), 404);

    let invalid = reassign_whole_task(
        &h.app,
        &h.cryptor,
        &dead_messaging(),
        &principal(w.sender, w.org, "x"),
        "not-a-uuid",
    )
    .await
    .unwrap_err();
    assert_eq!(
        (
            invalid.status(),
            invalid.body("")["error"]["message"].as_str().unwrap()
        ),
        (404, "task not found")
    );
    assert_eq!(row(&h, &w, a).await.status, "COMPLETED", "nothing changed");
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn member_reassign_reopens_one_row_without_touching_the_rest_or_the_counter() {
    let h = harness().await;
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    // `a` ignored their part while `b` is still working: the whole-task route cannot reach this.
    let w = world(&h, &[(a, "IGNORED"), (b, "ACKNOWLEDGED")], false, false).await;
    let me = principal(w.sender, w.org, "allocator");
    let task = w.task.to_string();

    let response = reassign_one_member(
        &h.app,
        &h.cryptor,
        &dead_messaging(),
        &me,
        &task,
        &a.to_string(),
    )
    .await
    .unwrap();
    assert_eq!(
        response,
        json!({"taskId": task, "assigneeId": a.to_string()})
    );
    let reopened = row(&h, &w, a).await;
    assert_eq!(
        (reopened.status.as_str(), reopened.status_version),
        ("SENT", 2)
    );
    assert_eq!(
        reopened.reassign_count, 0,
        "the member route does not bump reassign_count (legacy SQL)"
    );
    let untouched = row(&h, &w, b).await;
    assert_eq!(
        (untouched.status.as_str(), untouched.status_version),
        ("ACKNOWLEDGED", 1)
    );

    let events = assigned_events(&h, &w).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["assigneeId"], a.to_string());

    // `a` is SENT now: nothing left to reassign; an unknown member and a non-allocator are refused.
    let again = reassign_one_member(
        &h.app,
        &h.cryptor,
        &dead_messaging(),
        &me,
        &task,
        &a.to_string(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        (
            again.status(),
            again.body("")["error"]["message"].as_str().unwrap()
        ),
        (409, "member has nothing to reassign")
    );
    let unknown = reassign_one_member(
        &h.app,
        &h.cryptor,
        &dead_messaging(),
        &me,
        &task,
        &Uuid::now_v7().to_string(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        (
            unknown.status(),
            unknown.body("")["error"]["message"].as_str().unwrap()
        ),
        (404, "assignee not found on this task")
    );
    let forbidden = reassign_one_member(
        &h.app,
        &h.cryptor,
        &dead_messaging(),
        &principal(b, w.org, "b"),
        &task,
        &a.to_string(),
    )
    .await
    .unwrap_err();
    assert_eq!(forbidden.status(), 403);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_failed_project_channel_sync_is_reported_but_the_reopening_is_kept() {
    let h = harness().await;
    let a = Uuid::now_v7();
    let w = world(&h, &[(a, "COMPLETED")], false, true).await;
    let response = reassign_whole_task(
        &h.app,
        &h.cryptor,
        &dead_messaging(),
        &principal(w.sender, w.org, "allocator"),
        &w.task.to_string(),
    )
    .await
    .unwrap();
    assert_eq!(response["projectChannelSyncFailed"], true);
    assert_eq!(response["reassignedUserIds"], json!([a.to_string()]));
    assert_eq!(
        row(&h, &w, a).await.status,
        "SENT",
        "the sync runs after commit and cannot undo it"
    );
    assert_eq!(assigned_events(&h, &w).await.len(), 1);
}
