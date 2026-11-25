//! Token lifecycle (refresh worker, concurrent-refresh protection, expiry handling), connection
//! management (list, token-paste connect, disconnect with provider revocation), organisation
//! isolation and app-credential administration, against real PostgreSQL.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use axum::http::Method;
use bliss_db::system::SystemPurpose;
use common::fake::Fault;
use common::{Harness, caller, new_org};
use integrations_svc::creds::ServerCreds;
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

struct Row2 {
    status: String,
    access: Option<Vec<u8>>,
    refresh: Option<Vec<u8>>,
    last_error: Option<String>,
    failures: i32,
    next_in: Option<f64>,
    claimed: bool,
    expires_in: Option<f64>,
}

async fn row(h: &Harness, id: Uuid) -> Row2 {
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let r = sqlx::query(
        "SELECT status, access_token_enc, refresh_token_enc, last_error, refresh_failure_count, \
         EXTRACT(EPOCH FROM (refresh_next_attempt_at - now()))::float8, refresh_claimed_at IS NOT NULL, \
         EXTRACT(EPOCH FROM (token_expires_at - now()))::float8 \
         FROM integration_connections WHERE id = $1",
    )
    .bind(id)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Row2 {
        status: r.get(0),
        access: r.get(1),
        refresh: r.get(2),
        last_error: r.get(3),
        failures: r.get(4),
        next_in: r.get(5),
        claimed: r.get(6),
        expires_in: r.get(7),
    }
}

fn refresh_calls(h: &Harness) -> usize {
    h.fake
        .calls("/token")
        .iter()
        .filter(|c| c.form.get("grant_type").map(String::as_str) == Some("refresh_token"))
        .count()
}

async fn google_org(h: &Harness) -> (Uuid, Uuid) {
    let (org, admin) = (new_org(), Uuid::now_v7());
    h.isolate(org).await;
    h.save_google_app(org, admin, "c", "s").await;
    (org, Uuid::now_v7())
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn due_tokens_are_refreshed_and_rotated_refresh_tokens_are_stored() {
    let server = ServerCreds {
        ms_client_id: "ms".into(),
        ms_client_secret: "mss".into(),
        ms_tenant: "common".into(),
        ..Default::default()
    };
    let h = Harness::with(server, Duration::from_secs(10), Duration::from_secs(15)).await;
    let (org, user) = (new_org(), Uuid::now_v7());
    h.isolate(org).await;
    // expires in 5 minutes: inside the 10-minute refresh window.
    let due = h
        .seed_connection(
            org,
            Some(user),
            "teams",
            "at-old",
            Some("rt-1"),
            300,
            Some("a@x.io"),
        )
        .await;
    // far from expiry: must be left alone.
    let fresh = h
        .seed_connection(
            org,
            Some(Uuid::now_v7()),
            "teams",
            "at-fresh",
            Some("rt-f"),
            7200,
            Some("b@x.io"),
        )
        .await;
    h.fake
        .add_refresh_token("rt-1", json!({"mail": "a@x.io"}), true, "mss");
    let before_fresh = row(&h, fresh).await.access;

    assert_eq!(h.refresh_worker().refresh_due().await.unwrap(), 1);
    let r = row(&h, due).await;
    assert_eq!(r.status, "connected");
    assert!(
        h.decrypt(org, r.access.clone())
            .await
            .unwrap()
            .starts_with("at-r")
    );
    let new_refresh = h.decrypt(org, r.refresh.clone()).await.unwrap();
    assert!(
        new_refresh.starts_with("rt-rot-"),
        "Microsoft rotates the refresh token on use: {new_refresh}"
    );
    assert!((3590.0..=3600.0).contains(&r.expires_in.unwrap()));
    assert_eq!((r.failures, r.claimed, r.last_error), (0, false, None));
    assert_eq!(
        row(&h, fresh).await.access,
        before_fresh,
        "a token outside the window is untouched"
    );
    // The grant sent to the provider: refresh grant, central app credentials, scope for Microsoft.
    let call = &h.fake.calls("/token")[0].form;
    assert_eq!(
        (call["grant_type"].as_str(), call["client_secret"].as_str()),
        ("refresh_token", "mss")
    );
    assert!(call["scope"].contains("Chat.ReadWrite"));
    // A second sweep finds nothing due (the new expiry is an hour out).
    assert_eq!(h.refresh_worker().refresh_due().await.unwrap(), 0);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn concurrent_refresh_of_one_connection_calls_the_provider_once() {
    let h = Harness::new().await;
    let (org, user) = google_org(&h).await;
    let id = h
        .seed_connection(
            org,
            Some(user),
            "gmail",
            "at-old",
            Some("rt-race"),
            60,
            Some("r@x.io"),
        )
        .await;
    // Strict single-use rotation: whoever uses the old token second gets invalid_grant, which the
    // worker would wrongly record as a revoked grant if two replicas both called the provider.
    h.fake
        .add_refresh_token("rt-race", json!({"email": "r@x.io"}), true, "s");
    h.fake.fault(
        "token",
        Fault {
            delay: Some(Duration::from_millis(400)),
            ..Fault::default()
        },
    );
    let (a, b, c) = (h.refresh_worker(), h.refresh_worker(), h.refresh_worker());
    let (ra, rb, rc) = tokio::join!(a.refresh_due(), b.refresh_due(), c.refresh_due());
    for r in [ra, rb, rc] {
        r.unwrap();
    }
    assert_eq!(
        refresh_calls(&h),
        1,
        "exactly one replica called the provider"
    );
    let r = row(&h, id).await;
    assert_eq!(
        (r.status.as_str(), r.last_error, r.claimed),
        ("connected", None, false)
    );
    assert!(
        h.decrypt(org, r.refresh)
            .await
            .unwrap()
            .starts_with("rt-rot-")
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_revoked_grant_marks_the_connection_errored_and_it_is_not_retried() {
    let h = Harness::new().await;
    let (org, user) = google_org(&h).await;
    let id = h
        .seed_connection(
            org,
            Some(user),
            "gmail",
            "at",
            Some("rt-dead"),
            60,
            Some("d@x.io"),
        )
        .await;
    h.fake.add_refresh_token("rt-dead", json!({}), false, "s");
    h.fake.revoke_refresh_token("rt-dead");
    h.refresh_worker().refresh_due().await.unwrap();
    let r = row(&h, id).await;
    assert_eq!(r.status, "error");
    assert_eq!(
        r.last_error.as_deref(),
        Some("token refresh failed: 400: Token has been expired or revoked.")
    );
    assert_eq!((r.failures, r.claimed), (0, false));
    h.refresh_worker().refresh_due().await.unwrap();
    assert_eq!(
        refresh_calls(&h),
        1,
        "an errored connection is no longer swept"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn provider_outage_and_rate_limits_back_off_exponentially_without_marking_the_grant_dead() {
    let h = Harness::new().await;
    let (org, user) = google_org(&h).await;
    let id = h
        .seed_connection(
            org,
            Some(user),
            "gmail",
            "at",
            Some("rt-slow"),
            60,
            Some("s@x.io"),
        )
        .await;
    h.fake.add_refresh_token("rt-slow", json!({}), false, "s");
    for status in [503u16, 429] {
        h.fake.fault(
            "token",
            Fault {
                status: Some(status),
                ..Fault::default()
            },
        );
        // make it due again
        h.sys_exec("UPDATE integration_connections SET refresh_next_attempt_at = NULL, refresh_claimed_at = NULL WHERE id = $1", &[id]).await;
        h.refresh_worker().refresh_due().await.unwrap();
        let r = row(&h, id).await;
        assert_eq!(
            r.status, "connected",
            "{status} is transient, not a verdict on the grant"
        );
        assert!(!r.claimed);
        assert!(r.next_in.unwrap() > 0.0);
    }
    let r = row(&h, id).await;
    assert_eq!(r.failures, 2);
    // 30s * 2^failures-before-this-one: after the 2nd failure the delay is 60s (3rd: 120s ...).
    assert!(
        (50.0..=61.0).contains(&r.next_in.unwrap()),
        "{:?}",
        r.next_in
    );
    // Not due again until the back-off passes: a sweep makes no provider call.
    let calls = refresh_calls(&h);
    assert_eq!(h.refresh_worker().refresh_due().await.unwrap(), 0);
    assert_eq!(refresh_calls(&h), calls);
    // Recovery clears the failure state.
    h.fake.clear_faults();
    h.sys_exec(
        "UPDATE integration_connections SET refresh_next_attempt_at = NULL WHERE id = $1",
        &[id],
    )
    .await;
    h.refresh_worker().refresh_due().await.unwrap();
    let r = row(&h, id).await;
    assert_eq!(
        (r.status.as_str(), r.failures, r.next_in),
        ("connected", 0, None)
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_provider_timeout_is_transient_and_holds_no_database_connection() {
    let h = Harness::with(
        ServerCreds::default(),
        Duration::from_millis(300),
        Duration::from_millis(300),
    )
    .await;
    let (org, user) = google_org(&h).await;
    let id = h
        .seed_connection(
            org,
            Some(user),
            "gmail",
            "at",
            Some("rt-t"),
            60,
            Some("t@x.io"),
        )
        .await;
    h.fake.add_refresh_token("rt-t", json!({}), false, "s");
    h.fake.fault(
        "token",
        Fault {
            delay: Some(Duration::from_secs(2)),
            ..Fault::default()
        },
    );
    let started = std::time::Instant::now();
    h.refresh_worker().refresh_due().await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    let r = row(&h, id).await;
    assert_eq!((r.status.as_str(), r.failures), ("connected", 1));
    assert_eq!(
        refresh_calls(&h),
        1,
        "a refresh that may have rotated the token is not auto-retried"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_disconnect_or_reconnect_during_a_refresh_is_never_overwritten() {
    let h = Harness::new().await;
    let (org, user) = google_org(&h).await;
    let who = caller(org, user, &["member"], "enterprise");

    // (1) the user disconnects while the provider call is in flight.
    let id = h
        .seed_connection(
            org,
            Some(user),
            "gmail",
            "at",
            Some("rt-d"),
            60,
            Some("d@x.io"),
        )
        .await;
    h.fake.add_refresh_token("rt-d", json!({}), false, "s");
    h.fake.fault(
        "token",
        Fault {
            delay: Some(Duration::from_millis(600)),
            ..Fault::default()
        },
    );
    let worker = h.refresh_worker();
    let sweep = tokio::spawn(async move { worker.refresh_due().await });
    tokio::time::sleep(Duration::from_millis(250)).await;
    let r = h
        .request(
            Method::DELETE,
            &format!("/api/v1/integrations/{id}"),
            Some(&who),
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 204);
    sweep.await.unwrap().unwrap();
    let r = row(&h, id).await;
    assert_eq!(
        r.status, "revoked",
        "the old grant's tokens must not resurrect a removed connection"
    );
    assert!(r.access.is_none() && r.refresh.is_none());

    // (2) the user reconnects (new refresh token) while an OLD-grant refresh is in flight.
    let id = h
        .seed_connection(
            org,
            Some(user),
            "gmail",
            "at-1",
            Some("rt-old"),
            60,
            Some("e@x.io"),
        )
        .await;
    h.fake.add_refresh_token("rt-old", json!({}), false, "s");
    let worker = h.refresh_worker();
    let sweep = tokio::spawn(async move { worker.refresh_due().await });
    tokio::time::sleep(Duration::from_millis(250)).await;
    let (new_access, new_refresh) = {
        let mut tx = h
            .app
            .begin(bliss_db::Tenant::new(bliss_db::OrgId::new(org)))
            .await
            .unwrap();
        let a = h
            .state
            .cryptor
            .encrypt(&mut tx, &org.to_string(), Some("at-NEW"))
            .await
            .unwrap();
        let r = h
            .state
            .cryptor
            .encrypt(&mut tx, &org.to_string(), Some("rt-NEW"))
            .await
            .unwrap();
        sqlx::query("UPDATE integration_connections SET access_token_enc = $2, refresh_token_enc = $3 WHERE id = $1")
            .bind(id).bind(a.clone()).bind(r.clone()).execute(tx.conn()).await.unwrap();
        tx.commit().await.unwrap();
        (a, r)
    };
    sweep.await.unwrap().unwrap();
    let r = row(&h, id).await;
    assert_eq!(
        (r.access, r.refresh),
        (new_access, new_refresh),
        "the reconnect's credentials win"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn missing_app_credentials_surface_as_an_errored_connection_not_a_silent_failure() {
    let h = Harness::new().await;
    let org = new_org(); // no org Google app, no server fallback
    h.isolate(org).await;
    let id = h
        .seed_connection(
            org,
            Some(Uuid::now_v7()),
            "gmail",
            "at",
            Some("rt"),
            60,
            Some("n@x.io"),
        )
        .await;
    h.refresh_worker().refresh_due().await.unwrap();
    let r = row(&h, id).await;
    assert_eq!(r.status, "error");
    assert_eq!(
        r.last_error.as_deref(),
        Some("OAuth app credentials are no longer configured for this provider")
    );
    assert_eq!(refresh_calls(&h), 0);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn slack_token_paste_connect_validates_encrypts_and_is_admin_only() {
    let h = Harness::new().await;
    let (org, admin, member) = (new_org(), Uuid::now_v7(), Uuid::now_v7());
    let admin_who = caller(org, admin, &["org_admin"], "enterprise");
    let member_who = caller(org, member, &["member"], "enterprise");
    let uri = "/api/v1/integrations/slack/connect/start";
    h.fake.allow_slack_token("xoxb-good");

    let r = h
        .json(
            Method::POST,
            uri,
            Some(&member_who),
            json!({"botToken": "xoxb-good", "signingSecret": "sig"}),
        )
        .await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (403, "org_admin role required")
    );
    let r = h
        .json(
            Method::POST,
            uri,
            Some(&admin_who),
            json!({"botToken": "xoxb-good", "signingSecret": "  "}),
        )
        .await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (400, "missing credentials: signingSecret")
    );
    let r = h.json(Method::POST, uri, Some(&admin_who), json!({})).await;
    assert_eq!(
        r.json()["error"]["message"],
        "missing credentials: botToken, signingSecret"
    );
    // Slack rejects the token (HTTP 200 with ok:false): 400 and nothing stored.
    let r = h
        .json(
            Method::POST,
            uri,
            Some(&admin_who),
            json!({"botToken": "xoxb-bad", "signingSecret": "sig"}),
        )
        .await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (400, "Slack rejected the token: invalid_auth")
    );
    // Slack rate-limits the validation call: still a 400 with the throttle message (SlackRateLimited is a SlackError).
    h.fake.fault(
        "slack.auth_test",
        Fault {
            status: Some(429),
            retry_after: Some("5".into()),
            ..Fault::default()
        },
    );
    let r = h
        .json(
            Method::POST,
            uri,
            Some(&admin_who),
            json!({"botToken": "xoxb-good", "signingSecret": "sig"}),
        )
        .await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (400, "Slack rejected the token: 429: rate limited")
    );
    // Slack unreachable / 5xx: 502.
    h.fake.fault(
        "slack.auth_test",
        Fault {
            status: Some(500),
            ..Fault::default()
        },
    );
    let r = h
        .json(
            Method::POST,
            uri,
            Some(&admin_who),
            json!({"botToken": "xoxb-good", "signingSecret": "sig"}),
        )
        .await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (502, "couldn't reach Slack to validate the token")
    );
    assert_eq!(
        h.fake.calls("/slack/auth.test").len(),
        1 + 1 + 3,
        "5xx is retried 3 times; ok:false and 429 are not"
    );
    h.fake.clear_faults();

    let r = h
        .json(
            Method::POST,
            uri,
            Some(&admin_who),
            json!({"botToken": "xoxb-good", "signingSecret": "sig", "extra": "dropped"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let body = r.json();
    assert!(body["authorizeUrl"].is_null());
    let conn = &body["connection"];
    assert_eq!(
        (
            conn["provider"].as_str(),
            conn["scopeKind"].as_str(),
            conn["displayLabel"].as_str()
        ),
        (Some("slack"), Some("org"), Some("Acme"))
    );
    assert!(
        conn["webhookUrl"].is_null(),
        "slack receives no webhooks in the legacy registry"
    );
    assert!(
        !String::from_utf8_lossy(&r.body).contains("xoxb-good"),
        "tokens are never returned"
    );

    // At rest: ciphertext, with the metadata JSON written exactly as Python's json.dumps writes it.
    let id: Uuid = conn["id"].as_str().unwrap().parse().unwrap();
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let stored = sqlx::query("SELECT access_token_enc, metadata_enc, external_account_id_bidx, owner_user_id FROM integration_connections WHERE id = $1")
        .bind(id).fetch_one(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        h.decrypt(org, stored.get(0)).await.as_deref(),
        Some("xoxb-good")
    );
    assert_eq!(
        h.decrypt(org, stored.get(1)).await.as_deref(),
        Some(r#"{"botToken": "xoxb-good", "signingSecret": "sig"}"#)
    );
    assert_eq!(
        stored.get::<Option<Vec<u8>>, _>(2),
        Some(h.state.cryptor.blind_index("T-ACME").to_vec())
    );
    assert_eq!(
        stored.get::<Option<Uuid>, _>(3),
        None,
        "org-wide connection"
    );
    // Re-pasting the same workspace's token updates in place (same id), keeping one row.
    let r2 = h
        .json(
            Method::POST,
            uri,
            Some(&admin_who),
            json!({"botToken": "xoxb-good", "signingSecret": "sig2"}),
        )
        .await;
    assert_eq!(r2.json()["connection"]["id"], conn["id"]);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn listing_and_disconnect_enforce_organisation_and_ownership_boundaries() {
    let h = Harness::new().await;
    let (org_a, org_b) = (new_org(), new_org());
    let (alice, bob, admin_a, admin_b) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let alice_conn = h
        .seed_connection(
            org_a,
            Some(alice),
            "gmail",
            "at-a",
            Some("rt-a"),
            3600,
            Some("alice@x.io"),
        )
        .await;
    let bob_conn = h
        .seed_connection(
            org_a,
            Some(bob),
            "gmail",
            "at-b",
            Some("rt-b"),
            3600,
            Some("bob@x.io"),
        )
        .await;
    let org_wide = h
        .seed_connection(org_a, None, "slack", "xoxb-org", None, 3600, Some("T-ORG"))
        .await;
    let b_conn = h
        .seed_connection(
            org_b,
            Some(alice),
            "gmail",
            "at-x",
            Some("rt-x"),
            3600,
            Some("x@x.io"),
        )
        .await;

    // Listing: own + org-wide connections of the caller's org only; newest first; no tokens.
    let r = h
        .get(
            "/api/v1/integrations",
            Some(&caller(org_a, alice, &["member"], "enterprise")),
        )
        .await;
    let ids: Vec<String> = r
        .json()
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids, vec![org_wide.to_string(), alice_conn.to_string()]);
    assert!(!String::from_utf8_lossy(&r.body).contains("at-a"));
    // The same user id under ANOTHER org sees only that org's rows (never org A's).
    let r = h
        .get(
            "/api/v1/integrations",
            Some(&caller(org_b, alice, &["member"], "enterprise")),
        )
        .await;
    let ids: Vec<String> = r
        .json()
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids, vec![b_conn.to_string()]);
    // createdAt is Python isoformat of a UTC datetime.
    let created = r.json()[0]["createdAt"].as_str().unwrap().to_owned();
    assert!(
        created.ends_with("+00:00") && created.contains('T'),
        "{created}"
    );

    let delete = |org, user, roles: &'static [&'static str], id: Uuid| {
        let h = h.clone();
        async move {
            h.request(
                Method::DELETE,
                &format!("/api/v1/integrations/{id}"),
                Some(&caller(org, user, roles, "enterprise")),
                &[],
                None,
            )
            .await
        }
    };
    // Cross-org: an admin of org B cannot touch org A's connection (indistinguishable from absent).
    for target in [alice_conn, org_wide] {
        let r = delete(org_b, admin_b, &["org_admin"], target).await;
        assert_eq!(
            (r.status, r.json()["error"]["message"].as_str().unwrap()),
            (404, "connection not found")
        );
    }
    // Same org, other user: bob cannot remove alice's connection, even as org admin of org A.
    assert_eq!(
        delete(org_a, bob, &["member"], alice_conn).await.status,
        404
    );
    assert_eq!(
        delete(org_a, admin_a, &["org_admin"], alice_conn)
            .await
            .status,
        404
    );
    // An org-wide connection needs org_admin.
    assert_eq!(delete(org_a, bob, &["member"], org_wide).await.status, 404);
    assert_eq!(
        delete(org_a, admin_a, &["org_admin"], org_wide)
            .await
            .status,
        204
    );
    // Garbage id.
    assert_eq!(
        delete(org_a, alice, &["member"], Uuid::nil()).await.status,
        404
    );

    // Disconnect purges credentials but keeps an audit-able row; double-disconnect is a 404 only
    // if ownership fails (a revoked row is still the owner's, so it is idempotent here).
    assert_eq!(
        delete(org_a, alice, &["member"], alice_conn).await.status,
        204
    );
    let r = row(&h, alice_conn).await;
    assert_eq!(r.status, "revoked");
    assert!(r.access.is_none() && r.refresh.is_none());
    // bob's and org B's connections are intact.
    assert_eq!(row(&h, bob_conn).await.status, "connected");
    assert_eq!(row(&h, b_conn).await.status, "connected");
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn disconnect_revokes_at_the_provider_best_effort_and_still_purges_locally() {
    let h = Harness::new().await;
    let (org, user, admin) = (new_org(), Uuid::now_v7(), Uuid::now_v7());
    let who = caller(org, user, &["member"], "enterprise");
    let admin_who = caller(org, admin, &["org_admin"], "enterprise");
    let delete = |who: integrations_svc::app::Caller, id: Uuid| {
        let h = h.clone();
        async move {
            h.request(
                Method::DELETE,
                &format!("/api/v1/integrations/{id}"),
                Some(&who),
                &[],
                None,
            )
            .await
        }
    };

    // Gmail: the REFRESH token is the one revoked (it covers the whole grant).
    let gmail = h
        .seed_connection(
            org,
            Some(user),
            "gmail",
            "at-g",
            Some("rt-g"),
            3600,
            Some("g@x.io"),
        )
        .await;
    assert_eq!(delete(who.clone(), gmail).await.status, 204);
    assert_eq!(h.fake.calls("/revoke")[0].form["token"], "rt-g");
    // Slack: auth.revoke with the bot token.
    let slack = h
        .seed_connection(org, None, "slack", "xoxb-s", None, 3600, Some("T-S"))
        .await;
    assert_eq!(delete(admin_who.clone(), slack).await.status, 204);
    assert_eq!(
        h.fake.calls("/slack/auth.revoke")[0]
            .authorization
            .as_deref(),
        Some("Bearer xoxb-s")
    );
    // Teams has no revocation API in the legacy: nothing is called.
    let teams = h
        .seed_connection(
            org,
            Some(user),
            "teams",
            "at-t",
            Some("rt-t"),
            3600,
            Some("t@x.io"),
        )
        .await;
    assert_eq!(delete(who.clone(), teams).await.status, 204);
    assert_eq!(h.fake.calls("/revoke").len(), 1);
    // A provider failure never blocks the local purge.
    h.fake.fault(
        "revoke",
        Fault {
            status: Some(500),
            ..Fault::default()
        },
    );
    let failing = h
        .seed_connection(
            org,
            Some(user),
            "gmail",
            "at-f",
            Some("rt-f"),
            3600,
            Some("f@x.io"),
        )
        .await;
    assert_eq!(delete(who, failing).await.status, 204);
    let r = row(&h, failing).await;
    assert_eq!(
        (r.status.as_str(), r.access.is_none(), r.refresh.is_none()),
        ("revoked", true, true)
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn app_credential_admin_api_validates_in_the_legacy_order_and_never_returns_secrets() {
    let server = ServerCreds {
        ms_client_id: "ms-central".into(),
        ms_client_secret: "x".into(),
        ms_tenant: "contoso".into(),
        ..Default::default()
    };
    let h = Harness::with(server, Duration::from_secs(10), Duration::from_secs(15)).await;
    let (org, admin, member) = (new_org(), Uuid::now_v7(), Uuid::now_v7());
    let admin_who = caller(org, admin, &["org_admin"], "free");
    let member_who = caller(org, member, &["member"], "free");
    let put = |who: Option<integrations_svc::app::Caller>,
               vendor: &'static str,
               body: serde_json::Value| {
        let h = h.clone();
        async move {
            h.json(
                Method::PUT,
                &format!("/api/v1/integrations/app-credentials/{vendor}"),
                who.as_ref(),
                body,
            )
            .await
        }
    };
    let msg = |r: &common::Resp| {
        r.json()["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };

    assert_eq!(
        put(
            None,
            "google",
            json!({"clientId": "a", "clientSecret": "b"})
        )
        .await
        .status,
        401
    );
    // Body validation (422) precedes the role check (403), as in FastAPI.
    let r = put(Some(member_who.clone()), "google", json!({"clientId": "a"})).await;
    assert_eq!(r.status, 422);
    assert_eq!(r.json()["error"]["details"]["fields"][0]["type"], "missing");
    assert_eq!(
        r.json()["error"]["details"]["fields"][0]["loc"],
        json!(["body", "clientSecret"])
    );
    let r = put(
        Some(member_who.clone()),
        "google",
        json!({"clientId": "a", "clientSecret": "b"}),
    )
    .await;
    assert_eq!((r.status, msg(&r)), (403, "org_admin role required".into()));
    let r = put(
        Some(admin_who.clone()),
        "stripe",
        json!({"clientId": "a", "clientSecret": "b"}),
    )
    .await;
    assert_eq!(
        (r.status, msg(&r)),
        (
            404,
            "unknown vendor (expected one of: google, microsoft)".into()
        )
    );
    let r = put(
        Some(admin_who.clone()),
        "microsoft",
        json!({"clientId": "a", "clientSecret": "b"}),
    )
    .await;
    assert_eq!(r.status, 400);
    assert!(msg(&r).starts_with("Microsoft OAuth credentials are centrally managed"));
    let r = put(
        Some(admin_who.clone()),
        "google",
        json!({"clientId": " ", "clientSecret": "b"}),
    )
    .await;
    assert_eq!(msg(&r), "clientId and clientSecret are both required");
    let r = put(
        Some(admin_who.clone()),
        "google",
        json!({"clientId": "a", "clientSecret": "CHANGEME"}),
    )
    .await;
    assert_eq!(
        msg(&r),
        "that looks like placeholder text, not a real client secret"
    );
    let r = put(
        Some(admin_who.clone()),
        "google",
        json!({"clientId": "a", "clientSecret": "b", "tenant": "t"}),
    )
    .await;
    assert_eq!(msg(&r), "tenant applies to Microsoft only");

    let r = put(
        Some(admin_who.clone()),
        "google",
        json!({"clientId": " id-1 ", "clientSecret": " sec-1 ", "pubsubTopic": " topic "}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let body = r.json();
    assert_eq!(body["clientId"], "id-1");
    assert_eq!(body["pubsubTopic"], "topic");
    assert_eq!(
        (body["configured"].as_bool(), body["source"].as_str()),
        (Some(true), Some("org"))
    );
    assert_eq!(
        body["redirectUris"],
        json!(["https://app.test.example/ext/gmail/oauth/callback"])
    );
    assert!(body["updatedAt"].as_str().unwrap().ends_with("+00:00"));
    assert!(!String::from_utf8_lossy(&r.body).contains("sec-1"));

    // Anyone in the org can read the state (the client id is not a secret); Microsoft is the central app.
    let r = h
        .get("/api/v1/integrations/app-credentials", Some(&member_who))
        .await;
    let list = r.json();
    assert_eq!(list[0]["vendor"], "google");
    assert_eq!(
        list[1],
        json!({"vendor": "microsoft", "configured": true, "source": "server", "clientId": "ms-central",
        "tenant": "contoso", "pubsubTopic": null, "updatedAt": null, "providers": ["teams"],
        "redirectUris": ["https://app.test.example/ext/teams/oauth/callback"]})
    );
    assert!(!String::from_utf8_lossy(&r.body).contains("sec-1"));
    // Stored encrypted.
    let mut tx = h
        .admin
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let stored = sqlx::query("SELECT client_id_enc, client_secret_enc FROM provider_app_credentials WHERE org_id = $1 AND vendor = 'google'")
        .bind(org).fetch_one(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        h.decrypt(org, stored.get(1)).await.as_deref(),
        Some("sec-1")
    );
    // Another org sees nothing of it.
    let other = caller(new_org(), Uuid::now_v7(), &["org_admin"], "free");
    assert_eq!(
        h.get("/api/v1/integrations/app-credentials", Some(&other))
            .await
            .json()[0]["configured"],
        false
    );

    let del = |who: integrations_svc::app::Caller, vendor: &'static str| {
        let h = h.clone();
        async move {
            h.request(
                Method::DELETE,
                &format!("/api/v1/integrations/app-credentials/{vendor}"),
                Some(&who),
                &[],
                None,
            )
            .await
        }
    };
    assert_eq!(del(member_who, "google").await.status, 403);
    assert_eq!(del(admin_who.clone(), "stripe").await.status, 404);
    assert_eq!(del(admin_who.clone(), "google").await.status, 204);
    let r = del(admin_who, "google").await;
    assert_eq!((r.status, msg(&r)), (404, "not configured".into()));
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn unknown_routes_and_methods_answer_like_the_legacy_framework_and_webhook_paths_do_not_exist()
 {
    let h = Harness::new().await;
    for path in [
        "/ext/slack/webhook/abc",
        "/ext/whatsapp/webhook",
        "/ext/gmail/webhook",
        "/nope",
    ] {
        let r = h
            .request(Method::POST, path, None, &[], Some(b"{}".to_vec()))
            .await;
        assert_eq!(
            (r.status, r.json()),
            (404, json!({"detail": "Not Found"})),
            "{path}"
        );
    }
    let r = h
        .request(Method::PUT, "/api/v1/integrations", None, &[], None)
        .await;
    assert_eq!(
        (r.status, r.json()),
        (405, json!({"detail": "Method Not Allowed"}))
    );
}
