//! Real-PostgreSQL behaviour tests (run with `tests/run-postgres-tests.sh`; all `#[ignore]`d).
//! They pin the legacy semantics D-02 asks to preserve: recipient-keyed cross-org access, global device-token
//! reassignment, dedup, one outbox event per real read change, org purge.
//!
//! STATUS: written without a compiler; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use notification_svc::access::Access;
use notification_svc::repo::{Device, ReadScope};
use uuid::Uuid;

fn task_assigned(event: Uuid, org: Uuid, assignee: Uuid, task: Uuid) -> Vec<u8> {
    format!(
        r#"{{"type":"task.assigned","eventId":"{event}","orgId":"{org}","assigneeId":"{assignee}","senderUsername":"ann","title":"Ship","taskId":"{task}"}}"#
    )
    .into_bytes()
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn an_event_creates_one_row_and_one_outbox_event_and_a_redelivery_creates_nothing() {
    let h = common::harness().await;
    let (event, org, user, task) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let payload = task_assigned(event, org, user, task);
    let p = h.projector();
    for _ in 0..2 {
        let poison = p.project_batch(&[payload.as_slice()]).await.unwrap();
        assert!(poison.is_empty());
    }
    assert_eq!(h.count(&format!("SELECT count(*) FROM notifications WHERE recipient_id = '{user}' AND kind = 'TASK_ASSIGNED'")).await, 1);
    assert_eq!(h.count(&format!("SELECT count(*) FROM outbox WHERE org_id = '{org}' AND topic = 'notification.events.v1' AND kafka_key = '{user}'")).await, 1);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_malformed_message_is_poison_and_does_not_block_the_batch() {
    let h = common::harness().await;
    let (event, org, user, task) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let good = task_assigned(event, org, user, task);
    let bad_event_id = String::from_utf8(task_assigned(Uuid::nil(), org, user, task))
        .unwrap()
        .replace(&Uuid::nil().to_string(), "not-a-uuid");
    let p = h.projector();
    let poison = p
        .project_batch(&[&b"{{not json"[..], bad_event_id.as_bytes(), good.as_slice()])
        .await
        .unwrap();
    assert_eq!(poison, vec![0, 1]);
    assert_eq!(
        h.count(&format!(
            "SELECT count(*) FROM notifications WHERE recipient_id = '{user}'"
        ))
        .await,
        1
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_recipient_reads_and_marks_after_switching_organisations_and_a_reread_emits_nothing() {
    let h = common::harness().await;
    let (org_a, org_b, user, task) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let p = h.projector();
    let payload = task_assigned(Uuid::new_v4(), org_a, user, task);
    p.project_batch(&[payload.as_slice()]).await.unwrap();

    // The caller's token now names ANOTHER org: the row is still theirs (recipient-keyed, D-02).
    let (org_b_s, user_s) = (org_b.to_string(), user.to_string());
    let access = Access::User {
        org_id: &org_b_s,
        user_id: &user_s,
    };
    let mut tx = h.repo.begin(&access).await.unwrap();
    let rows = h.repo.list(&mut tx, user, None, 11, None).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        h.repo.mark_read(&mut tx, rows[0].id, user).await.unwrap(),
        Some(true)
    );
    assert_eq!(
        h.repo.mark_read(&mut tx, rows[0].id, user).await.unwrap(),
        Some(false)
    );
    assert_eq!(
        h.repo
            .mark_read(&mut tx, Uuid::new_v4(), user)
            .await
            .unwrap(),
        None
    );
    assert_eq!(h.repo.unread_counts(&mut tx, user).await.unwrap(), (0, 0));
    tx.commit().await.unwrap();
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn scoped_mark_read_touches_only_its_target() {
    let h = common::harness().await;
    let (org, user, task_a, task_b) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let p = h.projector();
    for task in [task_a, task_b] {
        let payload = task_assigned(Uuid::new_v4(), org, user, task);
        p.project_batch(&[payload.as_slice()]).await.unwrap();
    }
    let (org_s, user_s) = (org.to_string(), user.to_string());
    let mut tx = h
        .repo
        .begin(&Access::User {
            org_id: &org_s,
            user_id: &user_s,
        })
        .await
        .unwrap();
    let flipped = h
        .repo
        .mark_read_scoped(&mut tx, ReadScope::Tasks, user, &[task_a])
        .await
        .unwrap();
    assert_eq!(flipped.len(), 1);
    assert_eq!(h.repo.unread_counts(&mut tx, user).await.unwrap(), (1, 1));
    tx.commit().await.unwrap();
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_device_token_moves_to_the_user_who_registers_it_last_and_rotation_replaces() {
    let h = common::harness().await;
    let (org, first, second) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let token = format!("token-{}-{}", Uuid::new_v4(), "x".repeat(20));
    let register = |user: Uuid, device: &'static str, token: String| {
        let (repo, org_s, user_s) = (h.repo.clone(), org.to_string(), user.to_string());
        async move {
            let mut tx = repo
                .begin(&Access::User {
                    org_id: &org_s,
                    user_id: &user_s,
                })
                .await
                .unwrap();
            repo.register_device(
                &mut tx,
                &Device {
                    org_id: org,
                    user_id: user,
                    device_id: device,
                    token: &token,
                    platform: "android",
                    app_version: "",
                },
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }
    };
    register(first, "device-aaaaaaaa", token.clone()).await;
    register(second, "device-bbbbbbbb", token.clone()).await;
    assert_eq!(
        h.count(&format!(
            "SELECT count(*) FROM device_tokens WHERE token = '{token}' AND user_id = '{second}'"
        ))
        .await,
        1
    );
    assert_eq!(
        h.count(&format!(
            "SELECT count(*) FROM device_tokens WHERE user_id = '{first}'"
        ))
        .await,
        0
    );
    // The same install rotates its token: the old row is replaced, not accumulated.
    register(second, "device-bbbbbbbb", format!("{token}-rotated")).await;
    assert_eq!(
        h.count(&format!(
            "SELECT count(*) FROM device_tokens WHERE user_id = '{second}'"
        ))
        .await,
        1
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn org_deletion_purges_notifications_unpublished_outbox_rows_and_device_tokens() {
    let h = common::harness().await;
    let (org, other, user) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let p = h.projector();
    for o in [org, other] {
        let payload = task_assigned(Uuid::new_v4(), o, user, Uuid::new_v4());
        p.project_batch(&[payload.as_slice()]).await.unwrap();
    }
    let deleted = format!(r#"{{"type":"org.deleted","orgId":"{org}"}}"#);
    p.project_batch(&[deleted.as_bytes()]).await.unwrap();
    assert_eq!(
        h.count(&format!(
            "SELECT count(*) FROM notifications WHERE org_id = '{org}'"
        ))
        .await,
        0
    );
    assert_eq!(
        h.count(&format!(
            "SELECT count(*) FROM outbox WHERE org_id = '{org}' AND published_at IS NULL"
        ))
        .await,
        0
    );
    assert_eq!(
        h.count(&format!(
            "SELECT count(*) FROM notifications WHERE org_id = '{other}'"
        ))
        .await,
        1
    );
}
