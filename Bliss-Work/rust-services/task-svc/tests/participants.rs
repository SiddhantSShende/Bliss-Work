//! Add / withdraw participants against real PostgreSQL (FORCE RLS, non-BYPASSRLS app role), the real
//! cryptor, and an in-process fake messaging-svc. Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use bliss_db::system::SystemPurpose;
use bliss_db::{OrgId, Tenant};
use common::{Harness, harness, principal};
use serde_json::{Value, json};
use task_svc::messaging::MessagingClient;
use task_svc::participants::{AddParticipants, add_participants, withdraw_participant};
use uuid::Uuid;

type Seen = Arc<Mutex<Vec<(String, Option<String>, String, String)>>>;

#[derive(Clone)]
struct Channel {
    org: Uuid,
    members: Vec<Uuid>,
    name: &'static str,
}

#[derive(Clone)]
struct Fake {
    channels: Arc<Vec<(Uuid, Channel)>>,
    seen: Seen,
}

async fn members(
    State(fake): State<Fake>,
    Path(channel): Path<Uuid>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    fake.seen.lock().unwrap().push((
        channel.to_string(),
        headers
            .get("x-internal-token")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned),
        query["orgId"].clone(),
        query["callerId"].clone(),
    ));
    let Some((_, found)) = fake.channels.iter().find(|(id, _)| *id == channel) else {
        return (StatusCode::NOT_FOUND, Json(json!({})));
    };
    let caller: Uuid = query["callerId"].parse().unwrap();
    if found.org.to_string() != query["orgId"] || !found.members.contains(&caller) {
        return (StatusCode::NOT_FOUND, Json(json!({})));
    }
    (
        StatusCode::OK,
        Json(json!({
            "orgId": found.org.to_string(),
            "name": found.name,
            "memberIds": found.members.iter().map(Uuid::to_string).collect::<Vec<_>>(),
        })),
    )
}

async fn fake_messaging(channels: Vec<(Uuid, Channel)>) -> (MessagingClient, Seen) {
    let seen: Seen = Arc::default();
    let app = Router::new()
        .route("/internal/channels/{id}/members", get(members))
        .with_state(Fake {
            channels: Arc::new(channels),
            seen: Arc::clone(&seen),
        });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (
        MessagingClient::new(&format!("http://{address}"), "msg-token").unwrap(),
        seen,
    )
}

struct World {
    org: Uuid,
    sender: Uuid,
    task: Uuid,
}

/// One org with a task by `sender`; `active` users exist in user_projection (active) and `rows` are
/// the task's current assignees. Title/description are really encrypted.
async fn world(h: &Harness, active: &[Uuid], rows: &[(Uuid, &str)], past_deadline: bool) -> World {
    let w = World {
        org: Uuid::now_v7(),
        sender: Uuid::now_v7(),
        task: Uuid::now_v7(),
    };
    let org_text = w.org.to_string();
    let mut tx = h.app.begin(Tenant::new(OrgId::new(w.org))).await.unwrap();
    let title = h
        .cryptor
        .encrypt(&mut tx, &org_text, Some("Plan the offsite"))
        .await
        .unwrap();
    let description = h
        .cryptor
        .encrypt(&mut tx, &org_text, Some("Venues and dates"))
        .await
        .unwrap();
    for (user, name) in
        std::iter::once((&w.sender, "allocator")).chain(active.iter().map(|u| (u, "member")))
    {
        sqlx::query(
            "INSERT INTO user_projection (user_id, org_id, username, display_name, active) \
             VALUES ($1, $2, $3, $3, true) ON CONFLICT DO NOTHING",
        )
        .bind(user)
        .bind(w.org)
        .bind(name)
        .execute(tx.conn())
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(w.task)
    .bind(w.org)
    .bind(w.sender)
    .bind(title)
    .bind(description)
    .execute(tx.conn())
    .await
    .unwrap();
    for (assignee, status) in rows {
        sqlx::query(
            "INSERT INTO task_assignees (task_id, org_id, assignee_id, status, status_version) \
             VALUES ($1, $2, $3, CAST($4 AS assignee_status), 1)",
        )
        .bind(w.task)
        .bind(w.org)
        .bind(assignee)
        .bind(*status)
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

async fn assignee_rows(h: &Harness, w: &World) -> Vec<(Uuid, String, i32)> {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let mut rows = sqlx::query_as::<_, (Uuid, String, i32)>(
        "SELECT assignee_id, status::text, status_version FROM task_assignees WHERE task_id = $1",
    )
    .bind(w.task)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    rows.sort();
    rows
}

async fn events(h: &Harness, w: &World, kind: &str) -> Vec<Value> {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT payload::text FROM outbox WHERE topic = 'task.events.v1' \
           AND payload->>'type' = $1 AND payload->>'taskId' = $2::text ORDER BY id",
    )
    .bind(kind)
    .bind(w.task)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    rows.into_iter()
        .map(|(p,)| serde_json::from_str(&p).unwrap())
        .collect()
}

fn add(users: &[Uuid], channels: &[Uuid]) -> AddParticipants {
    AddParticipants {
        user_ids: users.iter().map(Uuid::to_string).collect(),
        channel_ids: channels.to_vec(),
    }
}

fn dead() -> MessagingClient {
    MessagingClient::new("http://127.0.0.1:1", "t").unwrap()
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn adding_people_and_a_channel_adds_each_person_once_and_tags_channel_events() {
    let h = harness().await;
    let (existing, named, via_channel, shared) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let w = world(
        &h,
        &[existing, named, via_channel, shared],
        &[(existing, "SENT")],
        false,
    )
    .await;
    let channel = Uuid::now_v7();
    let (messaging, seen) = fake_messaging(vec![(
        channel,
        Channel {
            org: w.org,
            members: vec![w.sender, shared, via_channel, existing],
            name: "Offsite",
        },
    )])
    .await;
    // `shared` is both named and in the channel: one assignment, and NOT tagged as channel-sourced.
    let response = add_participants(
        &h.app,
        &h.cryptor,
        &messaging,
        &principal(w.sender, w.org, "allocator"),
        &w.task.to_string(),
        add(&[named, shared], &[channel]),
    )
    .await
    .unwrap();

    let added: Vec<String> = response["addedUserIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    let mut expect = vec![named, shared, via_channel, w.sender];
    // The sender is a channel member too and is added as an assignee like anyone else in the channel.
    expect.sort();
    let mut got: Vec<Uuid> = added.iter().map(|s| s.parse().unwrap()).collect();
    got.sort();
    assert_eq!(
        got, expect,
        "existing assignee not re-added; everyone else once"
    );
    assert_eq!(response["addedChannelIds"], json!([channel.to_string()]));
    assert!(response.get("projectChannelSyncFailed").is_none());

    let rows = assignee_rows(&h, &w).await;
    assert_eq!(rows.len(), 5);
    assert!(
        rows.iter()
            .filter(|r| r.0 != existing)
            .all(|r| (r.1.as_str(), r.2) == ("SENT", 0))
    );

    let assigned = events(&h, &w, "task.assigned").await;
    assert_eq!(assigned.len(), 4);
    for event in &assigned {
        assert_eq!(event["title"], "Plan the offsite");
        assert_eq!(event["statusVersion"], 0);
        let id = event["assigneeId"]
            .as_str()
            .unwrap()
            .parse::<Uuid>()
            .unwrap();
        if id == via_channel {
            assert_eq!(event["channelId"], channel.to_string());
            assert_eq!(event["channelName"], "Offsite");
        } else if id == shared || id == named {
            assert!(
                event.get("channelId").is_none(),
                "named people are individual assignments"
            );
        }
    }
    {
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1.as_deref(), Some("msg-token"));
        assert_eq!(
            (&calls[0].2, &calls[0].3),
            (&w.org.to_string(), &w.sender.to_string())
        );
    }

    // Attached: the task now has the channel row.
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let attached: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_channels WHERE task_id = $1 AND channel_id = $2",
    )
    .bind(w.task)
    .bind(channel)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(attached, 1);

    // Repeating the same add is idempotent: nothing new, no events.
    let again = add_participants(
        &h.app,
        &h.cryptor,
        &messaging,
        &principal(w.sender, w.org, "allocator"),
        &w.task.to_string(),
        add(&[named], &[]),
    )
    .await
    .unwrap();
    assert_eq!(again, json!({"addedUserIds": [], "addedChannelIds": []}));
    assert_eq!(events(&h, &w, "task.assigned").await.len(), 4);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn add_refusals_write_nothing() {
    let h = harness().await;
    let (a, stranger, outsider) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let open = world(&h, &[a], &[(a, "ACKNOWLEDGED")], false).await;
    let who = principal(open.sender, open.org, "allocator");
    let task = open.task.to_string();

    // Nobody named.
    let error = add_participants(&h.app, &h.cryptor, &dead(), &who, &task, add(&[], &[]))
        .await
        .unwrap_err();
    assert_eq!(
        (
            error.status(),
            error.body("")["error"]["message"].as_str().unwrap()
        ),
        (400, "at least one person or channel required")
    );
    // A name that is not an active member of the org (unknown / other org / deactivated look the same).
    let error = add_participants(
        &h.app,
        &h.cryptor,
        &dead(),
        &who,
        &task,
        add(&[stranger], &[]),
    )
    .await
    .unwrap_err();
    assert_eq!(
        (
            error.status(),
            error.body("")["error"]["message"].as_str().unwrap()
        ),
        (
            400,
            "every participant must be an active member of your organisation"
        )
    );
    // A bystander who is neither sender nor active participant.
    let error = add_participants(
        &h.app,
        &h.cryptor,
        &dead(),
        &principal(outsider, open.org, "o"),
        &task,
        add(&[a], &[]),
    )
    .await
    .unwrap_err();
    assert_eq!(error.status(), 403);
    // Another org sees no such task.
    let error = add_participants(
        &h.app,
        &h.cryptor,
        &dead(),
        &principal(open.sender, Uuid::now_v7(), "x"),
        &task,
        add(&[a], &[]),
    )
    .await
    .unwrap_err();
    assert_eq!(error.status(), 404);
    // An unknown or foreign channel (the fake answers 404) and an unreachable messaging-svc.
    let (messaging, _) = fake_messaging(vec![]).await;
    let error = add_participants(
        &h.app,
        &h.cryptor,
        &messaging,
        &who,
        &task,
        add(&[], &[Uuid::now_v7()]),
    )
    .await
    .unwrap_err();
    assert_eq!(
        (
            error.status(),
            error.body("")["error"]["message"].as_str().unwrap()
        ),
        (404, "channel not found")
    );
    let error = add_participants(
        &h.app,
        &h.cryptor,
        &dead(),
        &who,
        &task,
        add(&[], &[Uuid::now_v7()]),
    )
    .await
    .unwrap_err();
    assert_eq!(error.status(), 503);
    assert_eq!(assignee_rows(&h, &open).await.len(), 1);
    assert!(events(&h, &open, "task.assigned").await.is_empty());

    // A completed task and a task past its deadline cannot be extended.
    let done = world(&h, &[a, stranger], &[(a, "COMPLETED")], false).await;
    let error = add_participants(
        &h.app,
        &h.cryptor,
        &dead(),
        &principal(done.sender, done.org, "s"),
        &done.task.to_string(),
        add(&[stranger], &[]),
    )
    .await
    .unwrap_err();
    assert_eq!(
        (
            error.status(),
            error.body("")["error"]["message"].as_str().unwrap()
        ),
        (409, "cannot add participants to a completed task")
    );
    // Fresh users: `user_projection` is keyed by user_id alone, so reusing `a`/`stranger` from the world above would leave them
    // registered under THAT org, and the (correct) membership check, which runs before the deadline check, would answer 400.
    let (late_a, late_stranger) = (Uuid::now_v7(), Uuid::now_v7());
    let late = world(&h, &[late_a, late_stranger], &[(late_a, "SENT")], true).await;
    let error = add_participants(
        &h.app,
        &h.cryptor,
        &dead(),
        &principal(late.sender, late.org, "s"),
        &late.task.to_string(),
        add(&[late_stranger], &[]),
    )
    .await
    .unwrap_err();
    assert_eq!(
        (
            error.status(),
            error.body("")["error"]["message"].as_str().unwrap()
        ),
        (409, "cannot add participants after the task's deadline")
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn an_active_participant_may_add_and_the_allocator_may_withdraw() {
    let h = harness().await;
    let (a, b, newcomer) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let w = world(
        &h,
        &[a, b, newcomer],
        &[(a, "SENT"), (b, "ACKNOWLEDGED")],
        false,
    )
    .await;
    let task = w.task.to_string();

    // A participant (not the sender) can modify membership.
    let ok = add_participants(
        &h.app,
        &h.cryptor,
        &dead(),
        &principal(a, w.org, "a"),
        &task,
        add(&[newcomer], &[]),
    )
    .await
    .unwrap();
    assert_eq!(ok["addedUserIds"], json!([newcomer.to_string()]));

    // Withdraw: only the allocator, never yourself, only active rows.
    let sender = principal(w.sender, w.org, "allocator");
    let error = withdraw_participant(&h.app, &principal(a, w.org, "a"), &task, &b.to_string())
        .await
        .unwrap_err();
    assert_eq!(
        (
            error.status(),
            error.body("")["error"]["message"].as_str().unwrap()
        ),
        (403, "only the allocator can withdraw a participant")
    );
    let error = withdraw_participant(&h.app, &sender, &task, &w.sender.to_string())
        .await
        .unwrap_err();
    assert_eq!(
        (
            error.status(),
            error.body("")["error"]["message"].as_str().unwrap()
        ),
        (400, "use Leave to remove your own assignment")
    );
    let error = withdraw_participant(&h.app, &sender, &task, "not-a-uuid")
        .await
        .unwrap_err();
    assert_eq!(
        (
            error.status(),
            error.body("")["error"]["message"].as_str().unwrap()
        ),
        (422, "invalid assignee id")
    );

    let done = withdraw_participant(&h.app, &sender, &task, &b.to_string())
        .await
        .unwrap();
    assert_eq!(
        done,
        json!({"withdrawnUserId": b.to_string(), "statusVersion": 2})
    );
    assert!(
        assignee_rows(&h, &w).await.iter().all(|r| r.0 != b),
        "the row is deleted"
    );
    let withdrawn = events(&h, &w, "task.withdrawn").await;
    assert_eq!(withdrawn.len(), 1);
    assert_eq!(withdrawn[0]["assigneeId"], b.to_string());
    assert_eq!(withdrawn[0]["statusVersion"], 2);
    assert_eq!(withdrawn[0]["assigneeUsername"], "member");
    assert_eq!(withdrawn[0]["members"][0], w.sender.to_string());

    // Already gone: 409.
    let error = withdraw_participant(&h.app, &sender, &task, &b.to_string())
        .await
        .unwrap_err();
    assert_eq!(
        (
            error.status(),
            error.body("")["error"]["message"].as_str().unwrap()
        ),
        (409, "participant is no longer active on this task")
    );
}
