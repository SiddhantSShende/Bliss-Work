//! Outbound send idempotency and failure classification, the transactional-outbox publisher and
//! organisation purge, against real PostgreSQL.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::Method;
use bliss_db::system::SystemPurpose;
use common::fake::Fault;
use common::{Harness, INTERNAL_TOKEN, caller, new_org};
use integrations_svc::workers::{OutboxWorker, Publish, WorkerError, purge_org};
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

async fn send(
    h: &Harness,
    org: Uuid,
    conn: Uuid,
    target: &str,
    message: Option<Uuid>,
) -> common::Resp {
    let mut body = json!({"orgId": org, "connectionId": conn, "target": target, "text": "hello"});
    if let Some(m) = message {
        body["messageId"] = json!(m);
    }
    h.request(
        Method::POST,
        "/internal/messages/send",
        None,
        &[
            ("content-type", "application/json"),
            ("x-internal-token", INTERNAL_TOKEN),
        ],
        Some(serde_json::to_vec(&body).unwrap()),
    )
    .await
}

fn msg(r: &common::Resp) -> String {
    r.json()["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

async fn attempt_status(h: &Harness, message: Uuid) -> Option<String> {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let v = sqlx::query_scalar("SELECT status FROM message_send_attempts WHERE message_id = $1")
        .bind(message)
        .fetch_optional(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    v
}

/// An org-wide Slack connection with a creator (the creator is the live-hub event recipient).
async fn slack_conn(h: &Harness, org: Uuid) -> Uuid {
    let id = h
        .seed_connection(
            org,
            None,
            "slack",
            "xoxb-1",
            None,
            3600,
            Some(&format!("T-{}", Uuid::now_v7())),
        )
        .await;
    h.sys_exec(
        "UPDATE integration_connections SET created_by = $2 WHERE id = $1",
        &[id, Uuid::now_v7()],
    )
    .await;
    id
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn internal_endpoint_requires_the_shared_secret_and_validates_before_authenticating() {
    let h = Harness::new().await;
    let (org, conn) = (new_org(), Uuid::now_v7());
    let body = serde_json::to_vec(
        &json!({"orgId": org, "connectionId": conn, "target": "C1", "text": "t"}),
    )
    .unwrap();
    for token in [None, Some("wrong"), Some("")] {
        let mut headers = vec![("content-type", "application/json")];
        if let Some(t) = token {
            headers.push(("x-internal-token", t));
        }
        let r = h
            .request(
                Method::POST,
                "/internal/messages/send",
                None,
                &headers,
                Some(body.clone()),
            )
            .await;
        assert_eq!(
            (r.status, msg(&r)),
            (401, "unauthorized".into()),
            "{token:?}"
        );
    }
    // FastAPI validates the body before the handler authenticates: a malformed body is a 422 even without the token.
    let r = h
        .request(
            Method::POST,
            "/internal/messages/send",
            None,
            &[("content-type", "application/json")],
            Some(br#"{"orgId": "x"}"#.to_vec()),
        )
        .await;
    assert_eq!(r.status, 422);
    let r = send(&h, org, conn, "C1", None).await;
    assert_eq!((r.status, msg(&r)), (404, "connection not found".into()));
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_message_is_sent_once_mirrored_and_announced_and_every_repeat_replays() {
    let h = Harness::new().await;
    let org = new_org();
    let conn = slack_conn(&h, org).await;
    let message = Uuid::now_v7();
    h.sys_exec("DELETE FROM outbox", &[]).await;

    let r = send(&h, org, conn, "C-general", Some(message)).await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let first = r.json();
    assert_eq!(first["status"], "sent");
    assert_eq!(first["provider"], "slack");
    assert!(
        first["externalId"]
            .as_str()
            .unwrap()
            .starts_with("1700000000.")
    );
    assert_eq!(attempt_status(&h, message).await.as_deref(), Some("sent"));

    // A redelivery replays the recorded outcome: sent, no externalId, and NO second provider call.
    for _ in 0..3 {
        let r = send(&h, org, conn, "C-general", Some(message)).await;
        assert_eq!(
            r.json(),
            json!({"status": "sent", "externalId": null, "provider": "slack"})
        );
    }
    assert_eq!(h.fake.calls("/slack/chat.postMessage").len(), 1);
    assert_eq!(
        h.fake.calls("/slack/chat.postMessage")[0].json,
        json!({"channel": "C-general", "text": "hello"})
    );

    // Mirrored into provider_activity (peer/body encrypted) and ONE outbox event, same transaction.
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let activity = sqlx::query("SELECT kind, direction, status, peer_enc, body_enc FROM provider_activity WHERE org_id = $1")
        .bind(org).fetch_all(tx.conn()).await.unwrap();
    let events = sqlx::query("SELECT topic, kafka_key, payload FROM outbox")
        .fetch_all(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(activity.len(), 1);
    assert_eq!(
        (
            activity[0].get::<String, _>(0),
            activity[0].get::<String, _>(1),
            activity[0].get::<String, _>(2)
        ),
        ("message".into(), "outbound".into(), "sent".into())
    );
    assert_eq!(
        h.decrypt(org, activity[0].get(3)).await.as_deref(),
        Some("C-general")
    );
    assert_eq!(
        h.decrypt(org, activity[0].get(4)).await.as_deref(),
        Some("hello")
    );
    assert_eq!(events.len(), 1);
    let event: Value = events[0].get(2);
    assert_eq!(events[0].get::<String, _>(0), "integration.events.v1");
    // Keyed by recipient (the connection's creator), signal-only (no message body or target).
    assert_eq!(
        events[0].get::<Option<String>, _>(1).as_deref(),
        event["recipientId"].as_str()
    );
    assert_eq!(event["type"], "integration.activity.created");
    assert_eq!(
        (
            event["provider"].as_str(),
            event["kind"].as_str(),
            event["direction"].as_str()
        ),
        (Some("slack"), Some("message"), Some("outbound"))
    );
    assert_eq!(event["connectionId"], json!(conn.to_string()));
    assert_eq!(event["orgId"], json!(org.to_string()));
    assert!(event["occurredAt"].as_str().unwrap().ends_with('Z'));
    let rendered = event.to_string();
    assert!(!rendered.contains("hello") && !rendered.contains("C-general"));
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn racing_duplicate_deliveries_result_in_exactly_one_provider_call() {
    let h = Harness::new().await;
    let org = new_org();
    let conn = slack_conn(&h, org).await;
    let message = Uuid::now_v7();
    h.fake.fault(
        "slack.post",
        Fault {
            delay: Some(Duration::from_millis(300)),
            ..Fault::default()
        },
    );
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let h = h.clone();
        tasks.spawn(async move { send(&h, org, conn, "C1", Some(message)).await });
    }
    let mut statuses = Vec::new();
    while let Some(r) = tasks.join_next().await {
        let r = r.unwrap();
        statuses.push((
            r.status,
            if r.status == 409 {
                msg(&r)
            } else {
                String::new()
            },
        ));
    }
    assert_eq!(
        h.fake.calls("/slack/chat.postMessage").len(),
        1,
        "{statuses:?}"
    );
    assert_eq!(statuses.iter().filter(|(s, _)| *s == 200).count(), 1);
    assert!(
        statuses
            .iter()
            .filter(|(s, _)| *s == 409)
            .all(|(_, m)| m == "this message is already being sent by another attempt")
    );
    assert_eq!(attempt_status(&h, message).await.as_deref(), Some("sent"));
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn failures_are_classified_into_retry_give_up_and_manual_review() {
    let h = Harness::with(
        Default::default(),
        Duration::from_millis(300),
        Duration::from_millis(300),
    )
    .await;
    let org = new_org();
    let conn = slack_conn(&h, org).await;
    let calls = || h.fake.calls("/slack/chat.postMessage").len();

    // 1. provider 5xx answer: definitive, claim FAILED (retryable by redelivery), 502.
    let m1 = Uuid::now_v7();
    h.fake.fault(
        "slack.post",
        Fault {
            status: Some(500),
            ..Fault::default()
        },
    );
    let r = send(&h, org, conn, "C1", Some(m1)).await;
    assert_eq!(
        (r.status, msg(&r)),
        (502, "the provider did not accept the message".into())
    );
    assert_eq!(
        calls(),
        1,
        "a non-idempotent send is never auto-retried after the request left"
    );
    assert_eq!(attempt_status(&h, m1).await.as_deref(), Some("failed"));
    // ... and the SAME message succeeds on redelivery once the provider recovers.
    h.fake.clear_faults();
    assert_eq!(send(&h, org, conn, "C1", Some(m1)).await.status, 200);
    assert_eq!(attempt_status(&h, m1).await.as_deref(), Some("sent"));

    // 2. 429: retryable -> 502 with the throttle text, claim failed.
    let m2 = Uuid::now_v7();
    h.fake.fault(
        "slack.post",
        Fault {
            status: Some(429),
            retry_after: Some("2".into()),
            ..Fault::default()
        },
    );
    let r = send(&h, org, conn, "C1", Some(m2)).await;
    assert_eq!((r.status, msg(&r)), (502, "429: rate limited".into()));
    assert_eq!(attempt_status(&h, m2).await.as_deref(), Some("failed"));
    h.fake.clear_faults();

    // 3. a definitive refusal (4xx answer / ok:false) -> 400 give up.
    let m3 = Uuid::now_v7();
    let r = send(&h, org, conn, "unknown-channel", Some(m3)).await;
    assert_eq!((r.status, msg(&r)), (400, "channel_not_found".into()));
    assert_eq!(attempt_status(&h, m3).await.as_deref(), Some("failed"));
    h.fake.fault(
        "slack.post",
        Fault {
            status: Some(403),
            ..Fault::default()
        },
    );
    let r = send(&h, org, conn, "C1", Some(Uuid::now_v7())).await;
    assert_eq!(
        (r.status, msg(&r)),
        (400, "the provider did not accept the message".into())
    );
    h.fake.clear_faults();

    // 4. AMBIGUOUS: the provider call timed out after the request left. The claim stays 'sending',
    //    the caller is told to review (409, never a 5xx its breaker could read as "fall back"),
    //    and a redelivery is refused rather than risking a duplicate.
    let m4 = Uuid::now_v7();
    h.fake.fault(
        "slack.post",
        Fault {
            delay: Some(Duration::from_secs(1)),
            ..Fault::default()
        },
    );
    let before = calls();
    let r = send(&h, org, conn, "C1", Some(m4)).await;
    assert_eq!(
        (r.status, msg(&r)),
        (
            409,
            "message send outcome unknown; needs manual review".into()
        )
    );
    assert_eq!(attempt_status(&h, m4).await.as_deref(), Some("sending"));
    h.fake.clear_faults();
    let r = send(&h, org, conn, "C1", Some(m4)).await;
    assert_eq!(
        (r.status, msg(&r)),
        (
            409,
            "this message is already being sent by another attempt".into()
        )
    );
    assert_eq!(calls(), before + 1, "the redelivery did not resend");

    // 5. unreachable provider (connection refused): provably nothing was sent -> failed + 502.
    let dead = Harness::with(
        Default::default(),
        Duration::from_millis(300),
        Duration::from_millis(300),
    )
    .await;
    // point this harness's slack endpoint at a closed port by dropping the fake.
    let org2 = new_org();
    let conn2 = slack_conn(&dead, org2).await;
    let mut http = integrations_svc::provider::ProviderHttp::with_phase_timeouts(
        integrations_svc::provider::Endpoints {
            slack_api: "http://127.0.0.1:1/slack".into(),
            ..Default::default()
        },
        Duration::from_millis(300),
        Duration::from_millis(300),
    )
    .unwrap();
    http.jitter = Arc::new(|_| 0.0);
    let mut state = dead.state.clone();
    state.http = Arc::new(http);
    let router = integrations_svc::app::router(state);
    let m5 = Uuid::now_v7();
    let body = serde_json::to_vec(&json!({"orgId": org2, "connectionId": conn2, "target": "C1", "text": "x", "messageId": m5})).unwrap();
    let response = tower::ServiceExt::oneshot(
        router,
        axum::http::Request::builder()
            .method("POST")
            .uri("/internal/messages/send")
            .header("content-type", "application/json")
            .header("x-internal-token", INTERNAL_TOKEN)
            .body(axum::body::Body::from(body))
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(response.status().as_u16(), 502);
    assert_eq!(attempt_status(&dead, m5).await.as_deref(), Some("failed"));
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn gmail_and_teams_failures_rearm_refresh_or_demand_review() {
    let h = Harness::new().await;
    let org = new_org();
    let gmail = h
        .seed_connection(
            org,
            Some(Uuid::now_v7()),
            "gmail",
            "at-g",
            Some("rt"),
            36000,
            Some("g@x.io"),
        )
        .await;
    let teams = h
        .seed_connection(
            org,
            Some(Uuid::now_v7()),
            "teams",
            "at-t",
            Some("rt"),
            36000,
            Some("t@x.io"),
        )
        .await;
    let expiry = |id: Uuid| {
        let h = h.clone();
        async move {
            h.sys_scalar::<f64>("SELECT EXTRACT(EPOCH FROM (token_expires_at - now()))::float8 FROM integration_connections WHERE id = $1", &[id]).await
        }
    };

    // Gmail success: external id + email kind; the MIME carries no padding and the right headers.
    let r = send(&h, org, gmail, "dest@example.com", Some(Uuid::now_v7())).await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    assert!(r.json()["externalId"].as_str().unwrap().starts_with("gm-"));
    let raw = h.fake.calls("/gmail/users/me/messages/send")[0].json["raw"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!raw.contains('='));
    let mime = String::from_utf8(
        base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, &raw).unwrap(),
    )
    .unwrap();
    assert!(
        mime.starts_with("To: dest@example.com\nSubject: Message from BlissWork\n"),
        "{mime}"
    );

    // 401 at send time is NOT a broken connection: retryable (502) and the token is re-armed for refresh.
    h.fake.fault(
        "gmail.send",
        Fault {
            status: Some(401),
            body: Some(json!({"error": {"message": "Invalid Credentials"}})),
            ..Fault::default()
        },
    );
    assert!(expiry(gmail).await > 3000.0);
    let m = Uuid::now_v7();
    let r = send(&h, org, gmail, "dest@example.com", Some(m)).await;
    assert_eq!((r.status, msg(&r)), (502, "Invalid Credentials".into()));
    assert!(
        expiry(gmail).await < 5.0,
        "token_expires_at re-armed so the refresh worker renews it"
    );
    assert_eq!(attempt_status(&h, m).await.as_deref(), Some("failed"));
    h.fake.clear_faults();

    // Gmail quota (403 + reason) is throttling, not a refusal.
    h.fake.fault(
        "gmail.send",
        Fault {
            status: Some(403),
            body: Some(
                json!({"error": {"message": "q", "errors": [{"reason": "userRateLimitExceeded"}]}}),
            ),
            ..Fault::default()
        },
    );
    let r = send(&h, org, gmail, "dest@example.com", Some(Uuid::now_v7())).await;
    assert_eq!((r.status, msg(&r)), (502, "q".into()));
    h.fake.clear_faults();
    // A header-injection attempt is refused locally, before any network I/O.
    let before = h.fake.calls("/gmail/users/me/messages/send").len();
    let r = send(
        &h,
        org,
        gmail,
        "a@b.io\nBcc: evil@e.io",
        Some(Uuid::now_v7()),
    )
    .await;
    assert_eq!(r.status, 400);
    assert!(msg(&r).starts_with("invalid message:"));
    assert_eq!(h.fake.calls("/gmail/users/me/messages/send").len(), before);

    // Teams: 504 may have been delivered -> ambiguous, manual review; 503 + Retry-After is plain throttling.
    h.fake.fault(
        "graph.send",
        Fault {
            status: Some(504),
            ..Fault::default()
        },
    );
    let m = Uuid::now_v7();
    let r = send(&h, org, teams, "19:chat@thread.v2", Some(m)).await;
    assert_eq!(
        (r.status, msg(&r)),
        (
            409,
            "message send outcome unknown; needs manual review".into()
        )
    );
    assert_eq!(attempt_status(&h, m).await.as_deref(), Some("sending"));
    h.fake.fault(
        "graph.send",
        Fault {
            status: Some(503),
            retry_after: Some("3".into()),
            ..Fault::default()
        },
    );
    let r = send(&h, org, teams, "19:chat@thread.v2", Some(Uuid::now_v7())).await;
    assert_eq!(r.status, 502);
    h.fake.clear_faults();
    // The chat id is percent-encoded into the path (no path traversal) and `..` is refused.
    assert_eq!(send(&h, org, teams, "a/b", None).await.status, 200);
    assert!(
        h.fake
            .calls("/graph/chats/")
            .iter()
            .any(|c| c.path == "/graph/chats/a%2Fb/messages"),
        "{:?}",
        h.fake
            .calls("/graph/chats/")
            .iter()
            .map(|c| c.path.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(send(&h, org, teams, "..", None).await.status, 400);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn repeated_provider_failures_open_the_breaker_and_stop_calling_the_provider() {
    let h = Harness::new().await;
    let org = new_org();
    let conn = slack_conn(&h, org).await;
    h.fake.fault(
        "slack.post",
        Fault {
            status: Some(500),
            ..Fault::default()
        },
    );
    for _ in 0..5 {
        assert_eq!(
            send(&h, org, conn, "C1", Some(Uuid::now_v7())).await.status,
            502
        );
    }
    let calls = h.fake.calls("/slack/chat.postMessage").len();
    let m = Uuid::now_v7();
    let r = send(&h, org, conn, "C1", Some(m)).await;
    assert_eq!((r.status, msg(&r)), (502, "slack circuit open".into()));
    assert_eq!(
        h.fake.calls("/slack/chat.postMessage").len(),
        calls,
        "fail fast: no call while open"
    );
    assert_eq!(
        attempt_status(&h, m).await.as_deref(),
        Some("failed"),
        "provably not sent, so redeliverable"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_connection_can_only_be_used_through_its_own_organisation() {
    let h = Harness::new().await;
    let (org_a, org_b) = (new_org(), new_org());
    let conn_a = slack_conn(&h, org_a).await;
    // Org B's trusted caller names org A's connection id under org B: indistinguishable from absent.
    let r = send(&h, org_b, conn_a, "C1", Some(Uuid::now_v7())).await;
    assert_eq!((r.status, msg(&r)), (404, "connection not found".into()));
    assert!(h.fake.calls("/slack/chat.postMessage").is_empty());
    // A revoked connection cannot send.
    let revoked = slack_conn(&h, org_b).await;
    h.sys_exec("UPDATE integration_connections SET status = 'revoked', access_token_enc = NULL WHERE id = $1", &[revoked]).await;
    assert_eq!(send(&h, org_b, revoked, "C1", None).await.status, 404);
    // The same message id used under two orgs never replays the other org's outcome.
    let message = Uuid::now_v7();
    let conn_b = slack_conn(&h, org_b).await;
    assert_eq!(
        send(&h, org_a, conn_a, "C1", Some(message)).await.status,
        200
    );
    let r = send(&h, org_b, conn_b, "C1", Some(message)).await;
    assert_eq!(
        (r.status, msg(&r)),
        (
            409,
            "this message is already being sent by another attempt".into()
        ),
        "fail closed: RLS hides org A's attempt row, so org B is neither replayed A's outcome nor allowed to send"
    );
}

// ── outbox ──────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct Recorder {
    sent: Arc<Mutex<Vec<(String, String, Value)>>>,
    fail_key: Arc<Mutex<Option<String>>>,
}

impl Publish for Recorder {
    async fn publish(&self, topic: &str, key: &[u8], payload: &[u8]) -> Result<(), String> {
        let key = String::from_utf8_lossy(key).to_string();
        if self.fail_key.lock().unwrap().as_deref() == Some(key.as_str()) {
            return Err("broker unavailable".to_owned());
        }
        self.sent.lock().unwrap().push((
            topic.to_owned(),
            key,
            serde_json::from_slice(payload).unwrap(),
        ));
        Ok(())
    }
}

async fn enqueue(h: &Harness, key: &str, n: i64, pad: usize) -> Uuid {
    let id = Uuid::now_v7();
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    bliss_outbox::OutboxTx::insert(
        tx.conn(),
        id,
        "integration.events.v1",
        Some(key),
        &json!({"n": n, "pad": "x".repeat(pad)}),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    id
}

async fn outbox_row(h: &Harness, id: Uuid) -> (bool, bool, i32, Option<String>) {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let r = sqlx::query("SELECT published_at IS NOT NULL, dead_lettered_at IS NOT NULL, publish_attempts, publish_error FROM outbox WHERE id = $1")
        .bind(id).fetch_one(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    (r.get(0), r.get(1), r.get(2), r.get(3))
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn outbox_publishes_in_order_charges_only_the_refused_row_and_dead_letters_poison() {
    let h = Harness::new().await;
    h.sys_exec("DELETE FROM outbox", &[]).await;
    let recorder = Recorder::default();
    let worker = OutboxWorker::new(h.app.clone(), recorder.clone());
    let ids = [
        enqueue(&h, "u1", 1, 0).await,
        enqueue(&h, "u1", 2, 0).await,
        enqueue(&h, "u2", 3, 0).await,
    ];

    // The broker refuses the SECOND row: the first is published, the batch stops there (per-key
    // order), and only the refused row is charged an attempt.
    *recorder.fail_key.lock().unwrap() = Some("u1".to_owned());
    let published = worker.drain_once().await;
    // u1 fails on its first row (it is first in order), so nothing is published and only row 1 is charged.
    assert!(matches!(published, Err(WorkerError::Broker(_))));
    assert_eq!(
        outbox_row(&h, ids[0]).await,
        (false, false, 1, Some("broker unavailable".into()))
    );
    assert_eq!(outbox_row(&h, ids[1]).await.2, 0);
    assert_eq!(outbox_row(&h, ids[2]).await.2, 0);
    assert!(recorder.sent.lock().unwrap().is_empty());

    // Recovery publishes everything, oldest first, with the key preserved.
    *recorder.fail_key.lock().unwrap() = None;
    assert_eq!(worker.drain_once().await.unwrap(), 3);
    let sent = recorder.sent.lock().unwrap().clone();
    assert_eq!(
        sent.iter()
            .map(|(_, k, v)| (k.as_str(), v["n"].as_i64().unwrap()))
            .collect::<Vec<_>>(),
        vec![("u1", 1), ("u1", 2), ("u2", 3)]
    );
    assert!(sent.iter().all(|(t, _, _)| t == "integration.events.v1"));
    for id in ids {
        assert!(outbox_row(&h, id).await.0);
    }
    // Nothing is published twice.
    assert_eq!(worker.drain_once().await.unwrap(), 0);

    // A row that has failed 599 times is quarantined by the 600th: it stops blocking the queue
    // (kept, not deleted: it is the only surviving copy of the event).
    let poison = enqueue(&h, "bad", 9, 0).await;
    let healthy = enqueue(&h, "good", 10, 0).await;
    h.sys_exec(
        "UPDATE outbox SET publish_attempts = 599 WHERE id = $1",
        &[poison],
    )
    .await;
    *recorder.fail_key.lock().unwrap() = Some("bad".to_owned());
    assert!(worker.drain_once().await.is_err());
    let (published, dead, attempts, _) = outbox_row(&h, poison).await;
    assert_eq!((published, dead, attempts), (false, true, 600));
    assert_eq!(
        worker.drain_once().await.unwrap(),
        1,
        "the healthy row behind it flows again"
    );
    assert!(outbox_row(&h, healthy).await.0);
    assert!(!outbox_row(&h, poison).await.0);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn oversized_events_are_set_aside_and_one_drainer_runs_at_a_time() {
    let h = Harness::new().await;
    h.sys_exec("DELETE FROM outbox", &[]).await;
    let recorder = Recorder::default();
    let worker = OutboxWorker::new(h.app.clone(), recorder.clone());
    let big = enqueue(&h, "u", 1, 1 << 20).await;
    let ok = enqueue(&h, "u", 2, 0).await;
    assert_eq!(worker.drain_once().await.unwrap(), 1);
    let (published, dead, _, error) = outbox_row(&h, big).await;
    assert_eq!((published, dead), (false, true));
    assert!(
        error
            .unwrap()
            .contains("exceeds the 1048576 byte publish limit")
    );
    assert!(outbox_row(&h, ok).await.0);

    // Another replica holding the drain lock: this replica skips the cycle and publishes nothing.
    let pending = enqueue(&h, "u", 3, 0).await;
    let mut holder = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    assert!(
        bliss_outbox::OutboxTx::try_advisory_lock(
            holder.conn(),
            integrations_svc::workers::OUTBOX_LOCK_KEY
        )
        .await
        .unwrap()
    );
    assert_eq!(worker.drain_once().await.unwrap(), 0);
    assert!(!outbox_row(&h, pending).await.0);
    holder.rollback().await.unwrap();
    assert_eq!(worker.drain_once().await.unwrap(), 1);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn org_deletion_purges_only_that_organisation_and_crypto_shreds_its_cached_key() {
    let h = Harness::new().await;
    let (a, b) = (new_org(), new_org());
    let admin = Uuid::now_v7();
    let mut blobs = Vec::new();
    for org in [a, b] {
        h.save_google_app(org, admin, "c", "s").await;
        let user = Uuid::now_v7();
        let who = caller(org, user, &["member"], "enterprise");
        let (q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await; // leaves one oauth_states row
        let (q2, state2, cookie2) = h.start_oauth(&who, "gmail", json!({})).await;
        h.fake.issue_code(
            &format!("code-{org}"),
            &q2["code_challenge"],
            &q2["redirect_uri"],
            "c",
            "s",
            json!({"email": format!("{org}@x.io")}),
            Some("rt"),
        );
        assert_eq!(
            h.callback(
                "gmail",
                &format!("code=code-{org}&state={state2}"),
                Some(&cookie2)
            )
            .await
            .status,
            302
        );
        let _ = (q, state, cookie);
        let conn = slack_conn(&h, org).await;
        assert_eq!(
            send(&h, org, conn, "C1", Some(Uuid::now_v7())).await.status,
            200
        );
        let mut tx = h
            .admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        let blob: Vec<u8> = sqlx::query_scalar("SELECT access_token_enc FROM integration_connections WHERE org_id = $1 AND provider = 'gmail'")
            .bind(org).fetch_one(tx.conn()).await.unwrap();
        tx.commit().await.unwrap();
        blobs.push(blob);
    }
    let count = |table: &'static str, org: Uuid| {
        let h = h.clone();
        async move {
            h.sys_scalar::<i64>(
                &format!("SELECT count(*) FROM {table} WHERE org_id = $1"),
                &[org],
            )
            .await
        }
    };
    let tables = integrations_svc::workers::PURGE_TABLES;
    for table in tables {
        assert!(
            count(table, a).await > 0 && count(table, b).await > 0,
            "{table} seeded for both orgs"
        );
    }
    let b_before: Vec<i64> = {
        let mut v = Vec::new();
        for t in tables {
            v.push(count(t, b).await);
        }
        v
    };

    let deleted = purge_org(&h.app, &h.state.cryptor, a).await.unwrap();
    assert!(deleted.contains_key("integration_connections") && deleted.contains_key("org_keys"));
    for table in tables {
        assert_eq!(
            count(table, a).await,
            0,
            "{table} purged for the deleted org"
        );
    }
    let mut after = Vec::new();
    for t in tables {
        after.push(count(t, b).await);
    }
    assert_eq!(after, b_before, "the other organisation is untouched");
    // Idempotent (a redelivery after a rebalance), and the data is unrecoverable: the DEK row is gone
    // and the cached plaintext key was dropped, so the surviving ciphertext cannot be opened.
    assert!(
        purge_org(&h.app, &h.state.cryptor, a)
            .await
            .unwrap()
            .is_empty()
    );
    let mut tx = h
        .app
        .begin(bliss_db::Tenant::new(bliss_db::OrgId::new(a)))
        .await
        .unwrap();
    assert!(
        h.state
            .cryptor
            .decrypt(&mut tx, &a.to_string(), Some(&blobs[0]))
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    // The other org still decrypts.
    assert!(
        h.decrypt(b, Some(blobs[1].clone()))
            .await
            .unwrap()
            .starts_with("at-")
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn retention_prunes_only_spent_rows_and_never_pending_or_dead_lettered_ones() {
    use integrations_svc::maintenance::{TARGETS, prune_target};
    let h = Harness::new().await;
    h.sys_exec("DELETE FROM outbox", &[]).await;
    let old_published = enqueue(&h, "k", 1, 0).await;
    let recent_published = enqueue(&h, "k", 2, 0).await;
    let pending = enqueue(&h, "k", 3, 0).await;
    let dead = enqueue(&h, "k", 4, 0).await;
    h.sys_exec(
        "UPDATE outbox SET published_at = now() - interval '8 days' WHERE id = $1",
        &[old_published],
    )
    .await;
    h.sys_exec(
        "UPDATE outbox SET published_at = now() - interval '1 day' WHERE id = $1",
        &[recent_published],
    )
    .await;
    h.sys_exec("UPDATE outbox SET dead_lettered_at = now() - interval '90 days', created_at = now() - interval '90 days' WHERE id = $1", &[dead]).await;
    h.sys_exec(
        "UPDATE outbox SET created_at = now() - interval '90 days' WHERE id = $1",
        &[pending],
    )
    .await;
    // An abandoned OAuth flow, long expired, and a live one.
    let org = new_org();
    let (stale, fresh) = (
        format!("stale-{}", Uuid::now_v7()),
        format!("fresh-{}", Uuid::now_v7()),
    );
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    for (state, interval) in [(&stale, "-3 days"), (&fresh, "10 minutes")] {
        sqlx::query(&format!("INSERT INTO oauth_states (state, org_id, owner_user_id, provider, expires_at) VALUES ($1, $2, $2, 'gmail', now() + interval '{interval}')"))
            .bind(state).bind(org).execute(tx.conn()).await.unwrap();
    }
    tx.commit().await.unwrap();

    let outbox = &TARGETS[0];
    assert_eq!(
        prune_target(&h.admin, outbox, true).await.unwrap(),
        1,
        "dry run reports, deletes nothing"
    );
    assert!(outbox_row_exists(&h, old_published).await);
    assert_eq!(prune_target(&h.admin, outbox, false).await.unwrap(), 1);
    assert!(!outbox_row_exists(&h, old_published).await);
    for kept in [recent_published, pending, dead] {
        assert!(outbox_row_exists(&h, kept).await, "{kept} must survive");
    }
    assert_eq!(prune_target(&h.admin, &TARGETS[2], false).await.unwrap(), 1);
    let left: i64 = h
        .sys_scalar(
            "SELECT count(*) FROM oauth_states WHERE org_id = $1",
            &[org],
        )
        .await;
    assert_eq!(left, 1, "only the long-expired state was removed");
}

async fn outbox_row_exists(h: &Harness, id: Uuid) -> bool {
    h.sys_scalar::<i64>("SELECT count(*) FROM outbox WHERE id = $1", &[id])
        .await
        == 1
}
