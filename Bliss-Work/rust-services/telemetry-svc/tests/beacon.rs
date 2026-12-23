//! Beacon ingest against real PostgreSQL (FORCE RLS, non-BYPASSRLS app role), the real cryptor and an
//! in-process fake auth-svc. Time is passed in, so credit and retry behaviour are deterministic.
//! Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use bliss_auth::authenticate::Principal;
use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{BlindIndexKey, Cryptor, DEFAULT_CACHE_TTL, DevKekProvider};
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig, OrgId, Tenant};
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use telemetry_svc::api::{TelemetryCryptor, WriteLimits};
use telemetry_svc::beacon::{RequestFacts, process_beacon, validate_beacon};
use uuid::Uuid;

struct Harness {
    admin: Db,
    app: Db,
    cryptor: TelemetryCryptor,
}

async fn harness() -> Harness {
    let admin_url = std::env::var("BLISS_TEST_TELEMETRY_ADMIN_URL").expect("admin DSN");
    let app_url = std::env::var("BLISS_TEST_TELEMETRY_APP_URL").expect("app DSN");
    assert!(admin_url.contains("telemetry-test") && app_url.contains("telemetry-test"));
    let mut admin_config = DbConfig::new("telemetry-svc-beacon-admin", admin_url);
    admin_config.privileged_role = PrivilegedRolePolicy::Warn;
    let admin = Db::connect(&admin_config).await.expect("admin database");
    bliss_db::migrate::run(&admin, Path::new("/services/telemetry-svc/migrations"))
        .await
        .expect("legacy telemetry-svc migrations");
    let mut tx = admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    sqlx::query("GRANT USAGE ON SCHEMA public TO telemetry_app_test")
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query(
        "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO telemetry_app_test",
    )
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let app = Db::connect(&DbConfig::new("telemetry-svc-beacon-app", app_url))
        .await
        .expect("app role");
    let kek =
        DevKekProvider::new("beacon-test-passphrase", b"beacon-test-salt-0123456789", 1).unwrap();
    let cryptor = Cryptor::new(
        kek,
        PgDekStore,
        BlindIndexKey::from_secret("beacon-test-blind"),
        DEFAULT_CACHE_TTL,
    );
    Harness {
        admin,
        app,
        cryptor,
    }
}

fn limits() -> WriteLimits {
    WriteLimits {
        first_beat_max_credit_ms: 120_000,
        max_new_sessions_per_minute: 10,
        max_clock_skew_future_seconds: 300,
        max_clock_backdate_seconds: 86_400,
        partition_days_ahead: 30,
    }
}

type Seen = Arc<Mutex<Vec<Value>>>;

async fn file_events(
    State((status, seen)): State<(u16, Seen)>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    seen.lock().unwrap().push(body);
    (
        StatusCode::from_u16(status).unwrap(),
        Json(json!({"written": 1, "duplicates": 0, "rejected": []})),
    )
}

async fn fake_auth(status: u16) -> (String, Seen) {
    let seen: Seen = Arc::default();
    let app = Router::new()
        .route("/internal/audit/file-events", post(file_events))
        .with_state((status, Arc::clone(&seen)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{address}"), seen)
}

fn who(org: Uuid, user: Uuid) -> Principal {
    Principal {
        user_id: user.to_string(),
        org_id: org.to_string(),
        roles: vec!["member".into()],
        username: "u".into(),
        session_id: Some(Uuid::now_v7().to_string()),
    }
}

fn facts() -> RequestFacts {
    RequestFacts {
        user_agent: Some("Mozilla/5.0 (Windows NT 10.0) Chrome/120 Safari/537".into()),
        ip: Some("203.0.113.77".into()),
        request_id: Some("req-1".into()),
    }
}

async fn send(
    h: &Harness,
    auth: &str,
    p: &Principal,
    body: Value,
    now: DateTime<Utc>,
) -> Result<(Uuid, usize), bliss_error::ApiError> {
    let beacon = validate_beacon(&Some(body)).expect("valid beacon");
    process_beacon(
        &h.app,
        &h.cryptor,
        &limits(),
        &reqwest::Client::new(),
        auth,
        "tok",
        p,
        beacon,
        &facts(),
        now,
    )
    .await
    .map(|ack| (ack.session_id, ack.accepted))
}

async fn scalar_i64(h: &Harness, sql: &str, org: Uuid) -> i64 {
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

fn base() -> DateTime<Utc> {
    Utc::now()
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn the_first_beat_opens_a_capped_session_and_stores_encrypted_events() {
    let h = harness().await;
    let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
    let p = who(org, user);
    let now = base();
    let (auth, seen) = fake_auth(200).await;
    let (session, accepted) = send(
        &h,
        &auth,
        &p,
        json!({
            "activeMs": 86_400_000, "idleMs": 5_000,
            "events": [
                {"action": "page.view", "clientEventId": "e1", "detail": {"route": "/secret/path"}},
                {"action": "heartbeat"},
                {"action": "file.opened"}
            ]
        }),
        now,
    )
    .await
    .unwrap();
    assert_eq!(
        accepted, 1,
        "a heartbeat is never stored and a client-named file.* action is dropped, so only page.view landed"
    );

    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let row = sqlx::query_as::<_, (i64, i64, String, Option<String>, bool)>(
        "SELECT active_ms, idle_ms, device_label, ip_prefix, ip_enc IS NOT NULL AND user_agent_enc IS NOT NULL \
           FROM user_sessions WHERE id = $1",
    ).bind(session).fetch_one(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        (row.0, row.1),
        (120_000, 0),
        "a new session's claim is capped at one flush interval"
    );
    assert_eq!(row.2, "Chrome · Windows");
    assert_eq!(row.3.as_deref(), Some("203.0.113.0/24"));
    assert!(row.4, "the raw address and user agent are stored encrypted");

    // The stored detail is ciphertext; decrypted in the org's tenant scope it is the sorted JSON.
    let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
    let blob: Vec<u8> = sqlx::query_scalar(
        "SELECT detail_enc FROM activity_events WHERE org_id = $1 AND action = 'page.view'",
    )
    .bind(org)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert!(!blob.windows(11).any(|w| w == b"/secret/pat"));
    let plain = h
        .cryptor
        .decrypt(&mut tx, &org.to_string(), Some(&blob))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(plain, r#"{"route":"/secret/path"}"#);
    tx.commit().await.unwrap();

    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM activity_events WHERE org_id = $1",
            org
        )
        .await,
        1
    );
    assert!(
        seen.lock().unwrap().is_empty(),
        "no file act, no audit call"
    );
    // Legacy-derived intervals exist (org tracking defaults to enabled) and are tenant-owned.
    assert!(scalar_i64(&h, "SELECT count(*) FROM activity_intervals WHERE org_id = $1 AND source = 'legacy_renderer'", org).await >= 1);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_retried_batch_is_not_credited_or_stored_twice() {
    let h = harness().await;
    let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
    let p = who(org, user);
    let t0 = base();
    let (auth, _) = fake_auth(200).await;
    let (session, _) = send(&h, &auth, &p, json!({"events": []}), t0)
        .await
        .unwrap();

    let batch = json!({"sessionId": session.to_string(), "clientEventId": "batch-9", "activeMs": 20_000, "idleMs": 0,
        "events": [{"action": "page.view", "clientEventId": "ev-9", "occurredAt": t0.to_rfc3339()}]});
    let (_, first) = send(&h, &auth, &p, batch.clone(), t0 + Duration::seconds(30))
        .await
        .unwrap();
    assert_eq!(first, 1);
    async fn credited_for(h: &Harness, session: Uuid) -> i64 {
        let mut tx = h
            .admin
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        let v = sqlx::query_scalar::<_, i64>("SELECT active_ms FROM user_sessions WHERE id = $1")
            .bind(session)
            .fetch_one(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        v
    }
    assert_eq!(
        credited_for(&h, session).await,
        20_000,
        "capped at the 30 s elapsed, claim was 20 s"
    );

    // The exact same batch again (lost ack): no event row, and no time credited a second time.
    let (_, second) = send(&h, &auth, &p, batch, t0 + Duration::seconds(60))
        .await
        .unwrap();
    assert_eq!(second, 0, "the event claim makes the retry a no-op");
    assert_eq!(credited_for(&h, session).await, 20_000);
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM activity_events WHERE org_id = $1",
            org
        )
        .await,
        1
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_file_open_gets_a_security_mirror_and_is_audited_after_commit() {
    let h = harness().await;
    let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
    let p = who(org, user);
    let now = base();
    let (auth, seen) = fake_auth(200).await;
    let body = json!({"events": [{"action": "attachment.opened", "category": "engagement", "clientEventId": "f1",
        "targetKind": "file", "targetId": "file-7",
        "detail": {"filename": "plan.pdf", "contextKind": "channel", "contextId": "c1", "contextName": "eng"}}]});
    let (_, accepted) = send(&h, &auth, &p, body.clone(), now).await.unwrap();
    assert_eq!(
        accepted, 1,
        "the derived mirror row does not count as accepted"
    );
    assert_eq!(scalar_i64(&h, "SELECT count(*) FROM activity_events WHERE org_id = $1 AND category = 'security' AND action = 'file.opened'", org).await, 1);
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM activity_events WHERE org_id = $1",
            org
        )
        .await,
        2
    );

    let first_event_id = {
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["orgId"], org.to_string());
        let event = &calls[0]["events"][0];
        assert_eq!(
            (
                event["action"].as_str(),
                event["fileName"].as_str(),
                event["contextName"].as_str()
            ),
            (Some("file.opened"), Some("plan.pdf"), Some("eng"))
        );
        assert_eq!(event["actorId"], user.to_string());
        assert_eq!(event["ip"], "203.0.113.77");
        assert_eq!(event["requestId"], "req-1");
        event["eventId"].clone()
    };

    // Retrying the same batch: no new rows, and the audit report is re-sent with the SAME event id.
    let (_, again) = send(&h, &auth, &p, body, now).await.unwrap();
    assert_eq!(again, 0);
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM activity_events WHERE org_id = $1",
            org
        )
        .await,
        2
    );
    assert_eq!(
        seen.lock().unwrap().last().unwrap()["events"][0]["eventId"],
        first_event_id
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn an_audit_failure_fails_the_beacon_but_the_rows_are_already_committed() {
    let h = harness().await;
    let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
    let (auth, _) = fake_auth(500).await;
    let error = send(&h, &auth, &who(org, user), json!({"events": [
        {"action": "attachment.downloaded", "clientEventId": "d1", "targetKind": "file", "targetId": "f"}]}), base())
        .await.unwrap_err();
    assert_eq!(error.status(), 503);
    assert_eq!(
        error.body("")["error"]["message"],
        "audit record unavailable, retry"
    );
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM activity_events WHERE org_id = $1",
            org
        )
        .await,
        2,
        "a failed audit call cannot roll back the activity rows"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn ending_closes_the_session_and_a_swept_id_gets_a_new_session() {
    let h = harness().await;
    let (org, user) = (Uuid::now_v7(), Uuid::now_v7());
    let p = who(org, user);
    let t0 = base();
    let (auth, _) = fake_auth(200).await;
    let (session, _) = send(&h, &auth, &p, json!({}), t0).await.unwrap();
    let (same, _) = send(
        &h,
        &auth,
        &p,
        json!({"sessionId": session.to_string(), "ended": true}),
        t0 + Duration::seconds(5),
    )
    .await
    .unwrap();
    assert_eq!(same, session);
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let reason: Option<String> =
        sqlx::query_scalar("SELECT end_reason FROM user_sessions WHERE id = $1")
            .bind(session)
            .fetch_one(tx.conn())
            .await
            .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(reason.as_deref(), Some("disconnect"));

    // The id is now taken by a CLOSED row: reviving it would erase the gap, so the client gets a new session.
    let (fresh, _) = send(
        &h,
        &auth,
        &p,
        json!({"sessionId": session.to_string()}),
        t0 + Duration::seconds(10),
    )
    .await
    .unwrap();
    assert_ne!(fresh, session);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn switching_interval_tracking_off_stops_the_derived_intervals_and_orgs_stay_isolated() {
    let h = harness().await;
    let (org, other, user) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let mut tx = h.app.begin(Tenant::new(OrgId::new(org))).await.unwrap();
    sqlx::query("INSERT INTO org_tracking_settings (org_id, interval_tracking_enabled, idle_threshold_seconds, updated_by) VALUES ($1, false, 300, $2)")
        .bind(org).bind(user).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    let (auth, _) = fake_auth(200).await;
    send(
        &h,
        &auth,
        &who(org, user),
        // The security record is the one client event that is still stored with the org switch off
        // (audit MSA-07/08), which keeps the cross-org RLS check below meaningful.
        json!({"activeMs": 10_000, "events": [{"action": "page.view"},
                {"action": "screenshot.attempted", "category": "security"}]}),
        base(),
    )
    .await
    .unwrap();
    send(
        &h,
        &auth,
        &who(other, user),
        json!({"activeMs": 10_000, "events": [{"action": "page.view"}]}),
        base(),
    )
    .await
    .unwrap();
    assert_eq!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM activity_intervals WHERE org_id = $1",
            org
        )
        .await,
        0,
        "tracking is off for this org"
    );
    assert!(
        scalar_i64(
            &h,
            "SELECT count(*) FROM activity_intervals WHERE org_id = $1",
            other
        )
        .await
            >= 1
    );
    // Another org's tenant scope sees none of this org's events.
    let mut tx = h.app.begin(Tenant::new(OrgId::new(other))).await.unwrap();
    let leaked: i64 = sqlx::query_scalar("SELECT count(*) FROM activity_events WHERE org_id = $1")
        .bind(org)
        .fetch_one(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(leaked, 0, "FORCE RLS");
}
