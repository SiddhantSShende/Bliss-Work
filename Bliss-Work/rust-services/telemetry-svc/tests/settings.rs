//! Audited `PUT /telemetry/settings` against real PostgreSQL (FORCE RLS, non-BYPASSRLS app role) and an
//! in-process fake auth-svc. Run through `tests/run-postgres-tests.sh`.
//!
//! STATUS: written without a compiler on the production host; never compiled or executed.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use bliss_auth::authenticate::Principal;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig, OrgId, Tenant};
use serde_json::{Value, json};
use telemetry_svc::api::TrackingSettings;
use telemetry_svc::settings::{RequestMeta, save_settings};
use uuid::Uuid;

async fn app_db() -> Db {
    let admin_url = std::env::var("BLISS_TEST_TELEMETRY_ADMIN_URL")
        .expect("BLISS_TEST_TELEMETRY_ADMIN_URL must name throwaway PostgreSQL");
    let app_url = std::env::var("BLISS_TEST_TELEMETRY_APP_URL")
        .expect("BLISS_TEST_TELEMETRY_APP_URL must name throwaway PostgreSQL");
    assert!(admin_url.contains("telemetry-test") && app_url.contains("telemetry-test"));
    let mut admin_config = DbConfig::new("telemetry-svc-settings-admin", admin_url);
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
    admin.close().await;
    Db::connect(&DbConfig::new("telemetry-svc-settings-app", app_url))
        .await
        .expect("non-BYPASSRLS app role")
}

type Seen = Arc<Mutex<Vec<(Option<String>, Value)>>>;

#[derive(Clone)]
struct Fake {
    status: u16,
    body: Value,
    seen: Seen,
}

async fn org_setting_events(
    State(fake): State<Fake>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let token = headers
        .get("x-internal-token")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    fake.seen.lock().unwrap().push((token, body));
    (StatusCode::from_u16(fake.status).unwrap(), Json(fake.body))
}

/// A fake auth-svc answering `status` / `body`; returns its base URL and the requests it saw.
async fn fake_auth(status: u16, body: Value) -> (String, Seen) {
    let seen: Seen = Arc::default();
    let app = Router::new()
        .route(
            "/internal/audit/org-setting-events",
            post(org_setting_events),
        )
        .with_state(Fake {
            status,
            body,
            seen: Arc::clone(&seen),
        });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{address}/"), seen)
}

fn admin(org: Uuid) -> Principal {
    Principal {
        user_id: Uuid::now_v7().to_string(),
        org_id: org.to_string(),
        roles: vec!["org_admin".to_owned()],
        username: "admin".to_owned(),
        session_id: None,
    }
}

fn meta() -> RequestMeta {
    RequestMeta {
        request_id: Some("req-1".to_owned()),
        ip: Some("192.0.2.7".to_owned()),
        user_agent: Some("test-agent".to_owned()),
    }
}

async fn stored(db: &Db, org: Uuid) -> Option<(bool, i32)> {
    let mut tx = db.begin(Tenant::new(OrgId::new(org))).await.unwrap();
    let row = sqlx::query_as::<_, (bool, i32)>(
        "SELECT interval_tracking_enabled, idle_threshold_seconds \
         FROM org_tracking_settings WHERE org_id = $1",
    )
    .bind(org)
    .fetch_optional(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    row
}

fn new_settings(enabled: bool, idle: i32) -> TrackingSettings {
    TrackingSettings {
        enabled,
        idle_threshold_seconds: idle,
    }
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_confirmed_change_is_audited_then_committed() {
    let db = app_db().await;
    let org = Uuid::now_v7();
    let who = admin(org);
    let (base, seen) = fake_auth(200, json!({"written": 2, "duplicates": 0, "rejected": []})).await;
    let client = reqwest::Client::new();

    // Defaults are (enabled, 300): changing both fields yields two audit events.
    let saved = save_settings(
        &db,
        &client,
        &base,
        "shared-secret",
        &who,
        new_settings(false, 600),
        &meta(),
    )
    .await
    .unwrap();
    assert_eq!((saved.enabled, saved.idle_threshold_seconds), (false, 600));
    assert_eq!(stored(&db, org).await, Some((false, 600)));

    let calls = seen.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0.as_deref(), Some("shared-secret"));
    assert_eq!(calls[0].1["orgId"], org.to_string());
    let events = calls[0].1["events"].as_array().unwrap();
    let settings: Vec<&str> = events
        .iter()
        .map(|e| e["setting"].as_str().unwrap())
        .collect();
    assert_eq!(
        settings,
        [
            "activity.tracking_enabled",
            "activity.idle_threshold_seconds"
        ]
    );
    assert_eq!(
        (&events[0]["previous"], &events[0]["new"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(
        (&events[1]["previous"], &events[1]["new"]),
        (&json!(300), &json!(600))
    );
    for event in events {
        assert_eq!(event["actorId"], who.user_id);
        assert_eq!(event["requestId"], "req-1");
        assert_eq!(event["ip"], "192.0.2.7");
        assert_eq!(event["userAgent"], "test-agent");
    }
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn an_audit_refusal_or_outage_means_the_setting_is_never_changed() {
    let db = app_db().await;
    let client = reqwest::Client::new();
    let attempt = |org: Uuid, base: String, token: &'static str| {
        let (db, client) = (db.clone(), client.clone());
        async move {
            save_settings(
                &db,
                &client,
                &base,
                token,
                &admin(org),
                new_settings(false, 120),
                &meta(),
            )
            .await
        }
    };

    // The actor is refused: 403, and nothing was written.
    let org = Uuid::now_v7();
    let (base, _) = fake_auth(
        200,
        json!({"written": 0, "duplicates": 0, "rejected": ["actor"]}),
    )
    .await;
    let error = attempt(org, base, "t").await.unwrap_err();
    assert_eq!(error.status(), 403);
    assert_eq!(
        error.body("")["error"]["message"],
        "not authorised to change this setting"
    );
    assert_eq!(stored(&db, org).await, None);

    // auth-svc errors, does not confirm every event, is unreachable, or has no secret: 503, nothing written.
    let org = Uuid::now_v7();
    let (base, _) = fake_auth(500, json!({})).await;
    assert_eq!(attempt(org, base, "t").await.unwrap_err().status(), 503);
    let (base, _) = fake_auth(200, json!({"written": 1, "duplicates": 0})).await;
    assert_eq!(
        attempt(org, base, "t").await.unwrap_err().status(),
        503,
        "2 events, 1 confirmed"
    );
    assert_eq!(
        attempt(org, "http://127.0.0.1:1".to_owned(), "t")
            .await
            .unwrap_err()
            .status(),
        503
    );
    let (base, seen) = fake_auth(200, json!({"written": 2, "duplicates": 0})).await;
    let error = attempt(org, base, "").await.unwrap_err();
    assert_eq!(error.status(), 503);
    assert!(
        seen.lock().unwrap().is_empty(),
        "no secret configured: nothing is even sent"
    );
    assert_eq!(stored(&db, org).await, None, "fail closed in every way");
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn redelivery_counts_and_unchanged_settings_need_no_audit_call() {
    let db = app_db().await;
    let client = reqwest::Client::new();
    let org = Uuid::now_v7();
    // Duplicates count towards confirmation (auth-svc writes one row per eventId).
    let (base, _) = fake_auth(200, json!({"written": 1, "duplicates": 1})).await;
    save_settings(
        &db,
        &client,
        &base,
        "t",
        &admin(org),
        new_settings(false, 600),
        &meta(),
    )
    .await
    .unwrap();
    assert_eq!(stored(&db, org).await, Some((false, 600)));

    // Saving the same values again changes nothing, so nothing is reported (even with auth-svc down).
    save_settings(
        &db,
        &client,
        "http://127.0.0.1:1",
        "t",
        &admin(org),
        new_settings(false, 600),
        &meta(),
    )
    .await
    .unwrap();

    // Another org's settings are never touched.
    assert_eq!(stored(&db, Uuid::now_v7()).await, None);
}
