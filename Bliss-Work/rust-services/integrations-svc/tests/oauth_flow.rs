//! OAuth authorization lifecycle against real PostgreSQL: start, state/PKCE/browser-session
//! validation, callback, token storage, cancellation and failure behaviour.
//!
//! Provider side is an in-process double that enforces real OAuth rules; this is not
//! real-provider parity (see docs/migration/rust/SERVICE_MIGRATIONS.md#integrations-svc).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use axum::http::Method;
use common::fake::Fault;
use common::{Harness, WEB_ORIGIN, caller, new_org};
use integrations_svc::app::Caller;
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

const IGNORE: &str = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh";

struct Conn {
    id: Uuid,
    status: String,
    access: Option<Vec<u8>>,
    refresh: Option<Vec<u8>>,
    expires_in: Option<f64>,
    scopes: Vec<String>,
    label: String,
    owner: Option<Uuid>,
    #[allow(dead_code)]
    last_error: Option<String>,
}

async fn conn(h: &Harness, org: Uuid, provider: &str) -> Vec<Conn> {
    let mut tx = h
        .admin
        .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let rows = sqlx::query(
        "SELECT id, status, access_token_enc, refresh_token_enc, \
         EXTRACT(EPOCH FROM (token_expires_at - now()))::float8, scopes, display_label, owner_user_id, last_error \
         FROM integration_connections WHERE org_id = $1 AND provider = $2 ORDER BY created_at",
    )
    .bind(org)
    .bind(provider)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    rows.iter()
        .map(|r| Conn {
            id: r.get(0),
            status: r.get(1),
            access: r.get(2),
            refresh: r.get(3),
            expires_in: r.get(4),
            scopes: r.get(5),
            label: r.get(6),
            owner: r.get(7),
            last_error: r.get(8),
        })
        .collect()
}

async fn state_rows(h: &Harness, org: Uuid) -> i64 {
    h.sys_scalar(
        "SELECT count(*) FROM oauth_states WHERE org_id = $1",
        &[org],
    )
    .await
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn authorization_code_flow_with_pkce_stores_encrypted_tokens_and_identity() {
    let _ = IGNORE;
    let h = Harness::new().await;
    let (org, admin, user) = (new_org(), Uuid::now_v7(), Uuid::now_v7());
    h.save_google_app(org, admin, "client-1", "secret-1").await;
    let who = caller(org, user, &["member"], "enterprise");
    let (q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await;

    assert_eq!(q["client_id"], "client-1");
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["access_type"], "offline");
    assert_eq!(q["prompt"], "consent");
    assert_eq!(
        q["redirect_uri"],
        "https://app.test.example/ext/gmail/oauth/callback"
    );
    assert!(q["scope"].contains("gmail.send") && q["scope"].contains("openid"));
    assert_eq!(state_rows(&h, org).await, 1);

    h.fake.issue_code(
        "code-1",
        &q["code_challenge"],
        &q["redirect_uri"],
        "client-1",
        "secret-1",
        json!({"email": "Person@Example.com"}),
        Some("rt-1"),
    );
    let r = h
        .callback(
            "gmail",
            &format!("code=code-1&state={state}"),
            Some(&cookie),
        )
        .await;
    assert_eq!(r.status, 302, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(
        r.location(),
        format!("{WEB_ORIGIN}/app/integrations?connected=gmail")
    );
    assert!(
        r.set_cookies()
            .iter()
            .any(|c| c.contains("Max-Age=0") && c.contains("Path=/ext"))
    );

    // The provider saw the PKCE verifier whose S256 is the challenge we advertised, and the exact
    // credentials the flow started with.
    let exchange = &h.fake.calls("/token")[0].form;
    assert_eq!(exchange["grant_type"], "authorization_code");
    assert_eq!(exchange["client_secret"], "secret-1");
    assert_eq!(exchange["redirect_uri"], q["redirect_uri"]);

    let rows = conn(&h, org, "gmail").await;
    assert_eq!(rows.len(), 1);
    let c = &rows[0];
    assert_eq!((c.status.as_str(), c.owner), ("connected", Some(user)));
    assert_eq!(c.label, "Person@Example.com");
    assert!(c.scopes.iter().any(|s| s.contains("gmail.send")));
    assert!(
        (3590.0..=3600.0).contains(&c.expires_in.unwrap()),
        "{:?}",
        c.expires_in
    );
    // Ciphertext at rest, plaintext only after decrypt.
    assert_ne!(c.access.as_deref(), Some(b"at-1".as_slice()));
    assert!(
        h.decrypt(org, c.access.clone())
            .await
            .unwrap()
            .starts_with("at-")
    );
    assert_eq!(
        h.decrypt(org, c.refresh.clone()).await.as_deref(),
        Some("rt-1")
    );
    // State is single-use and gone; the account's mention handle was derived in the same flow.
    assert_eq!(state_rows(&h, org).await, 0);
    let identities: i64 = h
        .sys_scalar(
            "SELECT count(*) FROM provider_identities WHERE org_id = $1 AND user_id = $2",
            &[org, user],
        )
        .await;
    assert_eq!(identities, 1);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn state_mismatch_unknown_state_and_browser_binding_are_rejected_without_consuming_the_state()
{
    let h = Harness::new().await;
    let (org, admin, user) = (new_org(), Uuid::now_v7(), Uuid::now_v7());
    h.save_google_app(org, admin, "c", "s").await;
    let who = caller(org, user, &["member"], "enterprise");
    let (q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await;
    h.fake.issue_code(
        "code-b",
        &q["code_challenge"],
        &q["redirect_uri"],
        "c",
        "s",
        json!({"email": "a@b.io"}),
        Some("rt"),
    );

    // unknown state
    let r = h
        .callback("gmail", "code=x&state=not-a-state", Some(&cookie))
        .await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (400, "invalid state")
    );
    // right state, no cookie / wrong cookie (a different browser: login-CSRF)
    for bad in [None, Some("bw_oauth_x=nope")] {
        let r = h
            .callback("gmail", &format!("code=code-b&state={state}"), bad)
            .await;
        assert_eq!(
            (r.status, r.json()["error"]["message"].as_str().unwrap()),
            (400, "invalid state")
        );
    }
    // state minted for gmail replayed against another provider's callback
    let r = h
        .callback(
            "teams",
            &format!("code=code-b&state={state}"),
            Some(&cookie),
        )
        .await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (400, "invalid state")
    );
    // missing parameters
    let r = h.callback("gmail", "state=only", Some(&cookie)).await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (400, "missing code/state")
    );

    // None of the above consumed the state or reached the provider.
    assert_eq!(state_rows(&h, org).await, 1);
    assert!(h.fake.calls("/token").is_empty());
    // The legitimate browser can still finish.
    let r = h
        .callback(
            "gmail",
            &format!("code=code-b&state={state}"),
            Some(&cookie),
        )
        .await;
    assert_eq!(r.status, 302);
    assert!(r.location().ends_with("?connected=gmail"));
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn state_is_single_use_and_expiry_is_enforced_after_consuming_it() {
    let h = Harness::new().await;
    let (org, admin, user) = (new_org(), Uuid::now_v7(), Uuid::now_v7());
    h.save_google_app(org, admin, "c", "s").await;
    let who = caller(org, user, &["member"], "enterprise");

    let (q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await;
    h.fake.issue_code(
        "c1",
        &q["code_challenge"],
        &q["redirect_uri"],
        "c",
        "s",
        json!({"email": "a@b.io"}),
        Some("rt"),
    );
    assert_eq!(
        h.callback("gmail", &format!("code=c1&state={state}"), Some(&cookie))
            .await
            .status,
        302
    );
    // Replay of the identical callback (browser back button, or an attacker with the URL).
    let replay = h
        .callback("gmail", &format!("code=c1&state={state}"), Some(&cookie))
        .await;
    assert_eq!(
        (
            replay.status,
            replay.json()["error"]["message"].as_str().unwrap()
        ),
        (400, "invalid state")
    );
    assert_eq!(
        h.fake.calls("/token").len(),
        1,
        "the provider is only ever contacted once"
    );

    // Expired state: refused AND consumed (it carries an encrypted client-secret snapshot).
    let (q2, state2, cookie2) = h.start_oauth(&who, "gmail", json!({})).await;
    h.fake.issue_code(
        "c2",
        &q2["code_challenge"],
        &q2["redirect_uri"],
        "c",
        "s",
        json!({"email": "z@b.io"}),
        None,
    );
    let mut tx = h
        .admin
        .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE oauth_states SET expires_at = now() - interval '1 second' WHERE state = $1",
    )
    .bind(&state2)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let r = h
        .callback("gmail", &format!("code=c2&state={state2}"), Some(&cookie2))
        .await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (400, "state expired")
    );
    assert_eq!(state_rows(&h, org).await, 0);
    assert_eq!(h.fake.calls("/token").len(), 1);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn provider_rejections_redirect_with_oauth_failed_and_store_nothing() {
    let h = Harness::new().await;
    let (org, admin, user) = (new_org(), Uuid::now_v7(), Uuid::now_v7());
    h.save_google_app(org, admin, "c", "s").await;
    let who = caller(org, user, &["member"], "enterprise");
    let expect_failed = |r: &common::Resp| {
        assert_eq!(r.status, 302);
        assert_eq!(
            r.location(),
            format!("{WEB_ORIGIN}/app/integrations?error=oauth_failed")
        );
    };

    // 1. invalid PKCE verifier: the provider recorded a DIFFERENT challenge.
    let (q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await;
    h.fake.issue_code(
        "bad-pkce",
        "some-other-challenge",
        &q["redirect_uri"],
        "c",
        "s",
        json!({"email": "a@b.io"}),
        None,
    );
    expect_failed(
        &h.callback(
            "gmail",
            &format!("code=bad-pkce&state={state}"),
            Some(&cookie),
        )
        .await,
    );
    // 2. expired authorization code.
    let (q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await;
    h.fake.issue_code(
        "old",
        &q["code_challenge"],
        &q["redirect_uri"],
        "c",
        "s",
        json!({"email": "a@b.io"}),
        None,
    );
    h.fake.expire_code("old");
    expect_failed(
        &h.callback("gmail", &format!("code=old&state={state}"), Some(&cookie))
            .await,
    );
    // 3. a code the provider never issued.
    let (_q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await;
    expect_failed(
        &h.callback(
            "gmail",
            &format!("code=forged&state={state}"),
            Some(&cookie),
        )
        .await,
    );
    // 4. identity lookup rejects the freshly issued token (invalid provider token).
    let (q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await;
    h.fake.issue_code(
        "idfail",
        &q["code_challenge"],
        &q["redirect_uri"],
        "c",
        "s",
        json!({"email": "a@b.io"}),
        None,
    );
    h.fake.fault(
        "userinfo",
        Fault {
            status: Some(401),
            ..Fault::default()
        },
    );
    expect_failed(
        &h.callback(
            "gmail",
            &format!("code=idfail&state={state}"),
            Some(&cookie),
        )
        .await,
    );
    h.fake.clear_faults();
    // 5. provider 5xx on the token endpoint (a code exchange is never retried after the request left).
    let (q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await;
    h.fake.issue_code(
        "five",
        &q["code_challenge"],
        &q["redirect_uri"],
        "c",
        "s",
        json!({"email": "a@b.io"}),
        None,
    );
    let before = h.fake.calls("/token").len();
    h.fake.fault(
        "token",
        Fault {
            status: Some(503),
            ..Fault::default()
        },
    );
    expect_failed(
        &h.callback("gmail", &format!("code=five&state={state}"), Some(&cookie))
            .await,
    );
    assert_eq!(
        h.fake.calls("/token").len(),
        before + 1,
        "single-use code: no retry after the request was sent"
    );

    assert!(
        conn(&h, org, "gmail").await.is_empty(),
        "no connection from any failed flow"
    );
    assert_eq!(
        state_rows(&h, org).await,
        0,
        "every attempted state was consumed"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn user_cancellation_consumes_the_state_only_for_the_right_browser() {
    let h = Harness::new().await;
    let (org, admin, user) = (new_org(), Uuid::now_v7(), Uuid::now_v7());
    h.save_google_app(org, admin, "c", "s").await;
    let who = caller(org, user, &["member"], "enterprise");

    let (_q, state, cookie) = h
        .start_oauth(&who, "gmail", json!({"returnTo": "desktop"}))
        .await;
    // Wrong browser: the state survives and the session cookie is NOT cleared.
    let r = h
        .callback(
            "gmail",
            &format!("error=access_denied&state={state}"),
            Some("bw_oauth_zzz=1"),
        )
        .await;
    assert_eq!(r.status, 302);
    assert_eq!(
        r.location(),
        format!("{WEB_ORIGIN}/app/integrations?error=access_denied")
    );
    assert!(r.set_cookies().is_empty());
    assert_eq!(state_rows(&h, org).await, 1);
    // The right browser: state consumed, and the DESKTOP return mode survives the error path.
    let r = h
        .callback(
            "gmail",
            &format!("error=access_denied&state={state}"),
            Some(&cookie),
        )
        .await;
    assert_eq!(r.status, 200);
    let page = String::from_utf8(r.body.clone()).unwrap();
    assert!(page.contains("taskboard://oauth?error=access_denied"));
    assert!(r.set_cookies().iter().any(|c| c.contains("Max-Age=0")));
    assert_eq!(state_rows(&h, org).await, 0);
    // The attacker-controlled error text is URL-encoded in the redirect target.
    let r = h
        .callback("gmail", "error=%3Cscript%3E%22&state=", None)
        .await;
    assert_eq!(
        r.location(),
        format!("{WEB_ORIGIN}/app/integrations?error=%3Cscript%3E%22")
    );
    assert!(
        h.fake.calls("/token").is_empty(),
        "cancellation never reaches the provider"
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn a_teammate_cannot_take_over_an_account_that_is_already_connected() {
    let h = Harness::new().await;
    let (org, admin, alice, bob) = (new_org(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    h.save_google_app(org, admin, "c", "s").await;
    let identity = json!({"email": "support@example.com"});
    let flow = |who: uuid::Uuid, code: &'static str, refresh: &'static str| {
        let h = h.clone();
        let identity = identity.clone();
        async move {
            let who = caller(org, who, &["member"], "enterprise");
            let (q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await;
            h.fake.issue_code(
                code,
                &q["code_challenge"],
                &q["redirect_uri"],
                "c",
                "s",
                identity,
                Some(refresh),
            );
            h.callback(
                "gmail",
                &format!("code={code}&state={state}"),
                Some(&cookie),
            )
            .await
        }
    };
    assert!(
        flow(alice, "a1", "rt-alice")
            .await
            .location()
            .ends_with("?connected=gmail")
    );
    let before = conn(&h, org, "gmail").await;
    let r = flow(bob, "b1", "rt-bob").await;
    assert_eq!(
        r.location(),
        format!("{WEB_ORIGIN}/app/integrations?error=already_connected_by_teammate")
    );
    let after = conn(&h, org, "gmail").await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].owner, Some(alice));
    assert_eq!(
        after[0].access, before[0].access,
        "alice's stored tokens are untouched"
    );
    assert_eq!(
        h.decrypt(org, after[0].refresh.clone()).await.as_deref(),
        Some("rt-alice")
    );
    // Alice reconnecting her own account refreshes it in place; no refresh token returned keeps the old one.
    assert!(
        flow(alice, "a2", "rt-alice-2")
            .await
            .location()
            .ends_with("?connected=gmail")
    );
    let again = conn(&h, org, "gmail").await;
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].id, before[0].id);
    assert_eq!(
        h.decrypt(org, again[0].refresh.clone()).await.as_deref(),
        Some("rt-alice-2")
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn credentials_are_snapshotted_at_start_so_mid_consent_rotation_cannot_break_the_exchange() {
    let h = Harness::new().await;
    let (org, admin, user) = (new_org(), Uuid::now_v7(), Uuid::now_v7());
    h.save_google_app(org, admin, "client-old", "secret-old")
        .await;
    let who = caller(org, user, &["member"], "enterprise");
    let (q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await;
    h.fake.issue_code(
        "rot",
        &q["code_challenge"],
        &q["redirect_uri"],
        "client-old",
        "secret-old",
        json!({"email": "a@b.io"}),
        None,
    );
    // The admin rotates the secret while the user is on the consent screen.
    h.save_google_app(org, admin, "client-new", "secret-new")
        .await;
    let r = h
        .callback("gmail", &format!("code=rot&state={state}"), Some(&cookie))
        .await;
    assert!(
        r.location().ends_with("?connected=gmail"),
        "{}",
        r.location()
    );
    assert_eq!(
        h.fake.calls("/token")[0].form["client_secret"],
        "secret-old"
    );

    // Credentials deleted mid-flow (state already holds a snapshot) still redeem; but a state whose
    // snapshot is empty AND has no fallback is reported as not_configured.
    let (_q, state, cookie) = h.start_oauth(&who, "gmail", json!({})).await;
    let mut tx = h
        .admin
        .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE oauth_states SET client_id_enc = NULL, client_secret_enc = NULL WHERE state = $1",
    )
    .bind(&state)
    .execute(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let r = h
        .callback("gmail", &format!("code=x&state={state}"), Some(&cookie))
        .await;
    assert_eq!(
        r.location(),
        format!("{WEB_ORIGIN}/app/integrations?error=not_configured")
    );
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn teams_flow_uses_the_central_microsoft_app_and_derives_all_handles() {
    let server = integrations_svc::creds::ServerCreds {
        ms_client_id: "ms-id".into(),
        ms_client_secret: "ms-secret".into(),
        ms_tenant: "contoso".into(),
        ..Default::default()
    };
    let h = Harness::with(
        server,
        std::time::Duration::from_secs(10),
        std::time::Duration::from_secs(15),
    )
    .await;
    let (org, user) = (new_org(), Uuid::now_v7());
    let who = caller(org, user, &["member"], "enterprise");
    let (q, state, cookie) = h.start_oauth(&who, "teams", json!({})).await;
    assert_eq!(q["client_id"], "ms-id");
    assert_eq!(
        q["redirect_uri"],
        "https://app.test.example/ext/teams/oauth/callback"
    );
    assert!(!q.contains_key("access_type"));
    h.fake.issue_code(
        "t1",
        &q["code_challenge"],
        &q["redirect_uri"],
        "ms-id",
        "ms-secret",
        json!({"id": "oid-123", "mail": "m@x.io", "userPrincipalName": "m@x.io"}),
        Some("rt-ms"),
    );
    let r = h
        .callback("teams", &format!("code=t1&state={state}"), Some(&cookie))
        .await;
    assert!(
        r.location().ends_with("?connected=teams"),
        "{}",
        r.location()
    );
    let rows = conn(&h, org, "teams").await;
    assert_eq!(rows[0].label, "m@x.io");
    let handles: i64 = h
        .sys_scalar(
            "SELECT count(*) FROM provider_identities WHERE org_id = $1",
            &[org],
        )
        .await;
    assert_eq!(handles, 2, "AAD object id + (deduplicated) email");
    // Nothing org-specific was needed: no per-org Microsoft credential row exists.
    let creds: i64 = h
        .sys_scalar(
            "SELECT count(*) FROM provider_app_credentials WHERE org_id = $1",
            &[org],
        )
        .await;
    assert_eq!(creds, 0);
}

#[tokio::test]
#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]
async fn connect_start_gates_entitlement_provider_configuration_and_return_mode() {
    let h = Harness::new().await;
    let (org, user) = (new_org(), Uuid::now_v7());
    let start = |provider: &'static str, who: Option<Caller>, body: serde_json::Value| {
        let h = h.clone();
        async move {
            h.json(
                Method::POST,
                &format!("/api/v1/integrations/{provider}/connect/start"),
                who.as_ref(),
                body,
            )
            .await
        }
    };
    // unauthenticated -> 401 before anything else, even for an unknown provider
    assert_eq!(start("nope", None, json!({})).await.status, 401);
    let free = caller(org, user, &["member"], "free");
    let r = start("nope", Some(free.clone()), json!({})).await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (404, "unknown provider")
    );
    let r = start("gmail", Some(free), json!({})).await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (403, "External Integrations requires the enterprise plan")
    );
    let ent = caller(org, user, &["member"], "enterprise");
    // OAuth app not configured -> 409 with the actionable sentence
    let r = start("gmail", Some(ent.clone()), json!({})).await;
    assert_eq!(r.status, 409);
    assert_eq!(
        r.json()["error"]["message"],
        "Gmail isn't set up for this workspace yet. Add your google OAuth app credentials first."
    );
    // WhatsApp is not a provider in the legacy registry.
    assert_eq!(
        start("whatsapp", Some(ent.clone()), json!({})).await.status,
        404
    );
    // non-object body
    let r = start("slack", Some(ent.clone()), json!([1])).await;
    assert_eq!(
        (r.status, r.json()["error"]["message"].as_str().unwrap()),
        (400, "invalid body")
    );
    // a client-supplied URL can never become the return target
    h.save_google_app(org, Uuid::now_v7(), "c", "s").await;
    let (_q, state, _cookie) = h
        .start_oauth(&ent, "gmail", json!({"returnTo": "https://evil.example/"}))
        .await;
    let stored: String = {
        let mut tx = h
            .admin
            .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
            .await
            .unwrap();
        let v = sqlx::query_scalar("SELECT redirect_after FROM oauth_states WHERE state = $1")
            .bind(&state)
            .fetch_one(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        v
    };
    assert_eq!(stored, "/app/integrations");
    let (_q, state, _cookie) = h
        .start_oauth(&ent, "gmail", json!({"returnTo": "desktop"}))
        .await;
    let mut tx = h
        .admin
        .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let stored: String =
        sqlx::query_scalar("SELECT redirect_after FROM oauth_states WHERE state = $1")
            .bind(&state)
            .fetch_one(tx.conn())
            .await
            .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(stored, "taskboard://oauth");
}
