//! Organisation creation (signup), login, refresh-token rotation / reuse detection (including races), logout, session management,
//! password change / reset and the cryptographic storage of PII, over real HTTP against a real Postgres (ports of
//! `test_refresh_reuse.py`, `test_create_org_lockout.py`, `test_login_lockout_second_factor.py`, `test_authz_version.py` (the DB half),
//! `test_user_dto_batch_decrypt.py` and the signup/password parts of the unit suite).
//!
//! These depend on the behaviour of `routes/orgs.rs`, `captcha.rs`, `security.rs` and `validate.rs` as they are in THIS worktree
//! (CAPTCHA is switched off with CAPTCHA_ENABLED=false; its gate is covered by `captcha.rs` unit tests, not here).

use serde_json::json;
use uuid::Uuid;

use crate::common::{Env, PASSWORD};
use crate::helpers::claims;

async fn authz_version(env: &Env, user: &str) -> i64 {
    env.scalar_i64(&format!(
        "SELECT authz_version FROM users WHERE id = '{user}'"
    ))
    .await
}

// ── organisation creation ────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn signup_creates_the_org_its_owner_a_trial_an_audit_trail_an_event_and_a_session() {
    let env = Env::new().await;
    let r = env
        .post("/auth/orgs", None, json!({"orgName": "Acme Ltd", "email": "Founder@Acme.example.com", "password": PASSWORD, "displayName": "The Founder"}))
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    let body = r.json();
    assert_eq!(body["user"]["roles"], json!(["org_admin"]));
    assert_eq!(body["user"]["orgName"], "Acme Ltd");
    assert_eq!(
        body["user"]["email"].as_str().unwrap().to_lowercase(),
        "founder@acme.example.com"
    );
    let user = body["user"]["id"].as_str().unwrap().to_owned();
    let org = body["user"]["orgId"].as_str().unwrap().to_owned();
    // the session: a verifiable access token whose claims come from the database
    let c = claims(body["accessToken"].as_str().unwrap());
    assert_eq!(
        (c["sub"].as_str(), c["org_id"].as_str(), c["iss"].as_str()),
        (Some(user.as_str()), Some(org.as_str()), Some("task-board"))
    );
    assert_eq!(c["roles"], json!(["org_admin"]));
    assert_eq!(c["av"], authz_version(&env, &user).await);
    assert!(
        c.get("aud").is_none(),
        "no audience claim: the verifiers refuse a truthy aud"
    );
    // the refresh token is stored hashed, never raw
    let raw = r.refresh_cookie().expect("refresh cookie");
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM refresh_tokens WHERE user_id = '{user}'"
        ))
        .await,
        1
    );
    assert_eq!(
        env.scalar_i64(&format!("SELECT count(*) FROM refresh_tokens WHERE token_hash = sha256(convert_to('{raw}', 'UTF8')) AND user_id = '{user}'")).await,
        1,
        "token_hash = SHA-256 of the raw secret"
    );
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM refresh_tokens WHERE encode(token_hash,'escape') = '{raw}'"
        ))
        .await,
        0
    );
    // the org, its Owner, a 7-day / 9-seat trial
    assert_eq!(
        env.scalar_str(&format!(
            "SELECT owner_user_id::text FROM orgs WHERE id = '{org}'"
        ))
        .await
        .as_deref(),
        Some(user.as_str())
    );
    let (status, limit, ok): (String, i32, bool) = sqlx::query_as(
        "SELECT subscription_status, member_limit, trial_ends_at BETWEEN now() + interval '6 days 23 hours' AND now() + interval '7 days 1 hour' \
         FROM organization_subscriptions WHERE org_id = $1::uuid",
    )
    .bind(&org)
    .fetch_one(&env.admin)
    .await
    .unwrap();
    assert_eq!((status.as_str(), limit, ok), ("TRIAL_ACTIVE", 9, true));
    // audit + chain, domain event, e-mail verification mail event, placement
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM audit_log WHERE org_id = '{org}' AND action = 'org.created'"
        ))
        .await,
        1
    );
    let mut tx = auth_svc::dbx::begin_org_str(&env.state.db, &org)
        .await
        .unwrap();
    assert!(
        auth_svc::audit::verify_audit_chain(&mut tx, &org)
            .await
            .unwrap()
            .ok
    );
    tx.commit().await.unwrap();
    assert_eq!(env.scalar_i64(&format!("SELECT count(*) FROM outbox WHERE payload->>'type' = 'user.created' AND payload->>'orgId' = '{org}'")).await, 1);
    assert_eq!(
        env.scalar_i64(
            "SELECT count(*) FROM outbox WHERE payload->>'type' = 'email.verification.requested'"
        )
        .await,
        1
    );
    assert_eq!(
        env.scalar_str(&format!(
            "SELECT home_site FROM routing_directory WHERE key_value = '{org}'"
        ))
        .await
        .as_deref(),
        Some("site-a")
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn signup_rejects_weak_passwords_bad_emails_and_missing_fields_and_creates_nothing() {
    let env = Env::new().await;
    for (body, what) in [
        (
            json!({"orgName": "A", "email": "a@a.example.com", "password": "short1!", "displayName": "X"}),
            "too short",
        ),
        (
            json!({"orgName": "A", "email": "a@a.example.com", "password": "alllowercaseletters", "displayName": "X"}),
            "policy",
        ),
        (
            json!({"orgName": "A", "email": "not-an-email", "password": PASSWORD, "displayName": "X"}),
            "email",
        ),
        (
            json!({"orgName": "A", "email": "a@a.example.com", "password": PASSWORD}),
            "missing displayName",
        ),
        (
            json!({"orgName": "", "email": "a@a.example.com", "password": PASSWORD, "displayName": "X"}),
            "empty org name",
        ),
    ] {
        let r = env.post("/auth/orgs", None, body).await;
        assert_eq!(r.status, 422, "{what}: {} {}", r.status, r.text());
    }
    assert_eq!(env.scalar_i64("SELECT count(*) FROM orgs").await, 0);
    assert_eq!(env.scalar_i64("SELECT count(*) FROM identities").await, 0);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_same_email_may_found_a_second_org_only_with_its_existing_password() {
    let env = Env::new().await;
    env.signup("Org One", "multi@x.example.com").await;
    let wrong = env
        .post("/auth/orgs", None, json!({"orgName": "Org Two", "email": "multi@x.example.com", "password": "Another-Passw0rd-1!", "displayName": "M"}))
        .await;
    assert_eq!(wrong.status, 401, "{}", wrong.text());
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM orgs").await,
        1,
        "the failed attempt created nothing"
    );
    let ok = env
        .post("/auth/orgs", None, json!({"orgName": "Org Two", "email": "multi@x.example.com", "password": PASSWORD, "displayName": "M"}))
        .await;
    assert_eq!(ok.status, 201, "{}", ok.text());
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM identities").await,
        1,
        "one shared credential"
    );
    assert_eq!(env.scalar_i64("SELECT count(*) FROM users").await, 2);
    // the org picker lists both memberships and switching mints a session in the other org
    let tok = ok.json()["accessToken"].as_str().unwrap().to_owned();
    let mine = env.get("/auth/orgs/mine", Some(&tok)).await;
    assert_eq!(mine.status, 200, "{}", mine.text());
    assert_eq!(mine.json().as_array().unwrap().len(), 2);
    let first_org = env
        .scalar_str("SELECT id::text FROM orgs WHERE name = 'Org One'")
        .await
        .unwrap();
    let sw = env
        .post(
            &format!("/auth/orgs/{first_org}/switch"),
            Some(&tok),
            json!({}),
        )
        .await;
    assert_eq!(sw.status, 200, "{}", sw.text());
    assert_eq!(
        claims(sw.json()["accessToken"].as_str().unwrap())["org_id"],
        first_org
    );
    // not a member -> 403
    let stranger = env.signup("Elsewhere", "other@x.example.com").await;
    let r = env
        .post(
            &format!("/auth/orgs/{first_org}/switch"),
            Some(&stranger.access),
            json!({}),
        )
        .await;
    assert_eq!(r.status, 403);
}

// ── cryptographic storage ────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn pii_is_stored_encrypted_with_a_blind_index_and_survives_dek_rotation() {
    let env = Env::new().await;
    let a = env
        .signup("Crypto Org", "secret.person@crypto.example.com")
        .await;
    let (enc, dn_enc, bidx): (Vec<u8>, Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT email_enc, display_name_enc, email_bidx FROM users WHERE id = $1::uuid",
    )
    .bind(&a.user_id)
    .fetch_one(&env.admin)
    .await
    .unwrap();
    let hay = String::from_utf8_lossy(&enc).to_lowercase();
    assert!(
        !hay.contains("secret.person") && enc.len() > 28,
        "ciphertext, not plaintext"
    );
    assert!(!String::from_utf8_lossy(&dn_enc).contains("Founder"));
    assert_eq!(
        bidx,
        env.state
            .cryptor
            .blind_index("secret.person@crypto.example.com")
            .to_vec(),
        "the blind index is deterministic and key-derived"
    );
    let keys: (i64, i32) = sqlx::query_as(
        "SELECT count(*), max(key_version)::int FROM org_keys WHERE org_id = $1::uuid",
    )
    .bind(&a.org_id)
    .fetch_one(&env.admin)
    .await
    .unwrap();
    assert_eq!(keys, (1, 1), "one wrapped DEK per org");
    let me = env.get("/auth/me", Some(&a.access)).await;
    assert_eq!(me.json()["email"], "secret.person@crypto.example.com");
    // rotate the org DEK through the internal endpoint: old ciphertext stays readable, new writes use the new version
    let r = env
        .send(
            "POST",
            &format!("/internal/keys/rotate/{}", a.org_id),
            None,
            Some(json!({})),
            &[("x-internal-token", crate::common::INTERNAL_TOKEN)],
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        (
            r.json()["oldVersion"].as_i64(),
            r.json()["newVersion"].as_i64()
        ),
        (Some(1), Some(2))
    );
    assert_eq!(
        env.get("/auth/me", Some(&a.access)).await.json()["email"],
        "secret.person@crypto.example.com"
    );
    let patched = env
        .send(
            "PATCH",
            "/auth/me",
            Some(&a.access),
            Some(json!({"displayName": "Rotated Name"})),
            &[],
        )
        .await;
    assert_eq!(patched.status, 200, "{}", patched.text());
    assert_eq!(
        env.get("/auth/me", Some(&a.access)).await.json()["displayName"],
        "Rotated Name"
    );
    // one org's key cannot decrypt another org's data: the rows carry per-org ciphertext
    let b = env.signup("Other Org", "someone@other.example.com").await;
    let enc_b: Vec<u8> = sqlx::query_scalar("SELECT email_enc FROM users WHERE id = $1::uuid")
        .bind(&b.user_id)
        .fetch_one(&env.admin)
        .await
        .unwrap();
    assert_ne!(enc_b, enc);
    // the password is an Argon2id PHC hash on the shared identity
    let h: String = sqlx::query_scalar("SELECT password_hash FROM identities")
        .fetch_one(&env.admin)
        .await
        .unwrap();
    assert!(h.starts_with("$argon2id$"), "{h}");
    assert!(auth_svc::password::verify_password(&h, PASSWORD).await);
    assert!(!auth_svc::password::verify_password(&h, "wrong").await);
}

// ── login ────────────────────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn login_succeeds_and_failures_are_indistinguishable_for_unknown_and_wrong() {
    let env = Env::new().await;
    let a = env.signup("Acme", "user@acme.example.com").await;
    let ok = env.login("USER@acme.example.com", PASSWORD).await;
    assert_eq!(ok.status, 200, "{}", ok.text());
    assert!(ok.refresh_cookie().is_some());
    assert_eq!(ok.json()["user"]["id"], a.user_id);
    let wrong = env
        .login("user@acme.example.com", "Wrong-Password-1!")
        .await;
    let unknown = env.login("nobody@acme.example.com", PASSWORD).await;
    assert_eq!((wrong.status, unknown.status), (401, 401));
    // (the envelope also carries a per-request id, which legitimately differs)
    assert_eq!(
        wrong.json()["error"]["code"],
        unknown.json()["error"]["code"],
        "no account oracle"
    );
    assert_eq!(
        wrong.json()["error"]["message"],
        unknown.json()["error"]["message"],
        "no account oracle"
    );
    assert_eq!(wrong.json()["error"]["message"], "invalid credentials");
    assert!(wrong.refresh_cookie().is_none());
    let sessions = env
        .scalar_i64("SELECT count(*) FROM audit_log WHERE action = 'auth.login'")
        .await;
    assert!(sessions >= 1);
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM audit_log WHERE action = 'auth.login_failed'")
            .await,
        1,
        "the failed attempt is audited"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn repeated_failures_lock_the_identity_and_the_counter_survives_the_rejection() {
    let env = Env::with(vec![
        ("LOGIN_MAX_FAILED_ATTEMPTS", "3"),
        ("LOCKOUT_MINUTES", "15"),
    ])
    .await;
    env.signup("Acme", "user@acme.example.com").await;
    // Python (routes/auth.py): the attempt that crosses the threshold answers 429 at once; the ones before it answer 401
    for attempt in 1..=3 {
        let want = if attempt < 3 { 401 } else { 429 };
        assert_eq!(
            env.login("user@acme.example.com", "Wrong-Password-1!")
                .await
                .status,
            want,
            "attempt {attempt}"
        );
        if attempt == 2 {
            // the increments were COMMITTED even though each answered with an error
            assert_eq!(
                env.scalar_i64("SELECT failed_login_count FROM identities")
                    .await,
                2
            );
        }
    }
    // crossing the threshold resets the counter and sets the lock (service.register_failed_login: `failed_login_count = 0, locked_until = now()+..`)
    assert_eq!(
        env.scalar_i64("SELECT failed_login_count FROM identities")
            .await,
        0
    );
    assert_eq!(
        env.scalar_i64(
            "SELECT (locked_until > now() + interval '14 minutes')::int FROM identities"
        )
        .await,
        1
    );
    let locked = env.login("user@acme.example.com", PASSWORD).await; // even the right password
    assert_eq!(locked.status, 429, "{}", locked.text());
    assert!(
        locked
            .headers
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<i64>().ok())
            .is_some_and(|s| s >= 1)
    );
    assert!(
        locked.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("temporarily locked")
    );
    env.exec("UPDATE identities SET locked_until = now() - interval '1 minute'")
        .await;
    let ok = env.login("user@acme.example.com", PASSWORD).await;
    assert_eq!(ok.status, 200, "{}", ok.text());
    assert_eq!(
        env.scalar_i64("SELECT failed_login_count FROM identities")
            .await,
        0,
        "a completed sign-in resets the counter"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_user_whose_every_membership_is_suspended_gets_a_specific_403_not_the_generic_401() {
    let env = Env::new().await;
    let owner = env.signup("Acme", "owner@acme.example.com").await;
    let a = env
        .invite_and_accept(&owner.access, "user@acme.example.com", "member", "user")
        .await;
    env.exec(&format!(
        "UPDATE users SET status = 'suspended' WHERE id = '{}'",
        a.user_id
    ))
    .await;
    let r = env.login("user@acme.example.com", PASSWORD).await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(
        r.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("deactivated"),
        "{}",
        r.text()
    );
    assert!(r.refresh_cookie().is_none());
}

// ── refresh-token rotation and reuse detection ───────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn refresh_rotates_the_token_inside_one_family_and_the_new_access_token_carries_current_roles()
 {
    let env = Env::new().await;
    let owner = env.signup("Acme", "owner@acme.example.com").await;
    let a = env
        .invite_and_accept(&owner.access, "user@acme.example.com", "org_admin", "user")
        .await;
    let r = env.refresh_with(&a.refresh).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let new_raw = r.refresh_cookie().expect("a new cookie");
    assert_ne!(new_raw, a.refresh);
    let rows: Vec<(bool, bool, String)> = sqlx::query_as(
        "SELECT revoked, rotated_to IS NOT NULL, family_id::text FROM refresh_tokens WHERE user_id = $1::uuid ORDER BY issued_at, id",
    )
    .bind(&a.user_id)
    .fetch_all(&env.admin)
    .await
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].0, rows[0].1),
        (true, true),
        "the old token is revoked and points at its successor"
    );
    assert_eq!((rows[1].0, rows[1].1), (false, false));
    assert_eq!(rows[0].2, rows[1].2, "same family");
    // roles in the NEW access token come from the database, not from the old one
    env.exec(&format!("UPDATE user_roles SET role_id = (SELECT id FROM roles WHERE name = 'member') WHERE user_id = '{}'", a.user_id)).await;
    let r2 = env.refresh_with(&new_raw).await;
    assert_eq!(r2.status, 200, "{}", r2.text());
    assert_eq!(
        claims(r2.json()["accessToken"].as_str().unwrap())["roles"],
        json!(["member"])
    );
}

/// A family whose first token was rotated into a second one long enough ago that the replay-grace window has passed.
async fn rotated_family(env: &Env) -> (String, String, String, String) {
    let a = env.signup("Acme", "user@acme.example.com").await;
    let stale = a.refresh.clone();
    let r = env.refresh_with(&stale).await;
    let current = r.refresh_cookie().unwrap();
    env.exec(&format!(
        "UPDATE refresh_tokens SET issued_at = now() - interval '10 minutes' WHERE user_id = '{}'",
        a.user_id
    ))
    .await;
    (a.user_id, stale, current, a.org_id)
}

async fn revoked_flags(env: &Env, user: &str) -> Vec<bool> {
    sqlx::query_scalar(
        "SELECT revoked FROM refresh_tokens WHERE user_id = $1::uuid ORDER BY issued_at, id",
    )
    .bind(user)
    .fetch_all(&env.admin)
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn replaying_a_rotated_token_revokes_the_whole_family_and_the_revocation_persists() {
    let env = Env::new().await;
    let (user, stale, current, _) = rotated_family(&env).await;
    let rejected = env.refresh_with(&stale).await;
    assert_eq!(rejected.status, 401);
    assert_eq!(rejected.json()["code"], "reused");
    // what matters is the CURRENT token: the copy a thief would be holding. The rejection was committed, not rolled back.
    assert_eq!(revoked_flags(&env, &user).await, vec![true, true]);
    assert_eq!(env.refresh_with(&current).await.status, 401);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_first_replay_inside_the_grace_window_is_tolerated_once_and_a_second_revokes_the_family()
{
    let env = Env::new().await;
    let a = env.signup("Acme", "user@acme.example.com").await;
    let stale = a.refresh.clone();
    let first = env.refresh_with(&stale).await;
    assert_eq!(first.status, 200);
    // the same token again, immediately (a retry after a lost response): the FIRST replay gets a sibling...
    let replay = env.refresh_with(&stale).await;
    assert_eq!(replay.status, 200, "{}", replay.text());
    // ...but it cannot be chained: the second replay is reuse and the family is revoked
    let again = env.refresh_with(&stale).await;
    assert_eq!(
        (again.status, again.json()["code"].clone()),
        (401, json!("reused"))
    );
    assert!(
        revoked_flags(&env, &a.user_id).await.iter().all(|r| *r),
        "every token of the family is revoked"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_deactivated_member_is_rejected_and_the_family_stays_revoked() {
    let env = Env::new().await;
    let owner = env.signup("Acme", "owner@acme.example.com").await;
    let a = env
        .invite_and_accept(&owner.access, "user@acme.example.com", "member", "user")
        .await;
    env.exec(&format!(
        "UPDATE users SET status = 'suspended' WHERE id = '{}'",
        a.user_id
    ))
    .await;
    let rejected = env.refresh_with(&a.refresh).await;
    assert_eq!(
        (rejected.status, rejected.json()["code"].clone()),
        (401, json!("deactivated"))
    );
    assert_eq!(revoked_flags(&env, &a.user_id).await, vec![true]);
    // a user row that is gone entirely is treated the same way
    let user = Uuid::new_v4().to_string();
    let raw = "x".repeat(43);
    env.exec(&format!(
        "INSERT INTO refresh_tokens (id, user_id, token_hash, family_id, expires_at) VALUES (gen_random_uuid(), '{user}', sha256(convert_to('{raw}','UTF8')), gen_random_uuid(), now() + interval '1 day')"
    ))
    .await;
    let r = env.refresh_with(&raw).await;
    assert_eq!(
        (r.status, r.json()["code"].clone()),
        (401, json!("deactivated"))
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn unknown_missing_and_expired_tokens_are_rejected_with_their_codes_and_touch_no_family() {
    let env = Env::new().await;
    let (user, _stale, current, _) = rotated_family(&env).await;
    let before = revoked_flags(&env, &user).await;
    let unknown = env.refresh_with("not-a-token-anyone-issued").await;
    assert_eq!(
        (unknown.status, unknown.json()["code"].clone()),
        (401, json!("unknown"))
    );
    assert_eq!(
        revoked_flags(&env, &user).await,
        before,
        "an unknown token touches no family"
    );
    let missing = env.post("/auth/refresh", None, json!({})).await;
    assert_eq!(
        (missing.status, missing.json()["code"].clone()),
        (401, json!("missing"))
    );
    env.exec(&format!("UPDATE refresh_tokens SET expires_at = now() - interval '1 second' WHERE user_id = '{user}' AND NOT revoked")).await;
    let expired = env.refresh_with(&current).await;
    assert_eq!(
        (expired.status, expired.json()["code"].clone()),
        (401, json!("expired"))
    );
    // the legacy rejection body is {"detail", "code"}, not the error envelope
    assert_eq!(expired.json()["detail"], "invalid refresh token");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_cookie_is_accepted_like_a_body_token_and_a_wrong_origin_is_refused() {
    let env = Env::new().await;
    let a = env.signup("Acme", "user@acme.example.com").await;
    let r = env
        .send(
            "POST",
            "/auth/refresh",
            None,
            None,
            &[("cookie", &format!("refresh_token={}", a.refresh))],
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let bad = env
        .send(
            "POST",
            "/auth/refresh",
            None,
            Some(json!({"token": r.refresh_cookie().unwrap()})),
            &[("origin", "https://evil.example")],
        )
        .await;
    assert_eq!(bad.status, 403, "{}", bad.text());
}

/// The race the revocation logic exists for: many requests presenting the SAME token at once. The row lock serialises them. NOTE (shared with
/// the Python service): the presented token row is locked and its replay_granted_at marker is claimed before a grace sibling is minted, so
/// the burst can have at most one ordinary rotation plus one grace replay. What is guaranteed, and asserted:
/// no 5xx, every other response is reuse, one family, and one ordinary refresh followed by a stale replay ends with the family fully revoked.
#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn concurrent_refreshes_with_one_token_never_error_stay_in_one_family_and_the_family_ends_revoked()
 {
    let env = Env::new().await;
    let a = env.signup("Acme", "user@acme.example.com").await;
    let (r1, r2, r3, r4, r5, r6, r7, r8) = tokio::join!(
        env.refresh_with(&a.refresh),
        env.refresh_with(&a.refresh),
        env.refresh_with(&a.refresh),
        env.refresh_with(&a.refresh),
        env.refresh_with(&a.refresh),
        env.refresh_with(&a.refresh),
        env.refresh_with(&a.refresh),
        env.refresh_with(&a.refresh)
    );
    let all = [r1, r2, r3, r4, r5, r6, r7, r8];
    let ok: Vec<&crate::common::Resp> = all.iter().filter(|r| r.status == 200).collect();
    let reused = all
        .iter()
        .filter(|r| r.status == 401 && r.json()["code"] == "reused")
        .count();
    assert!(!ok.is_empty(), "the first request must rotate");
    assert!(
        ok.len() <= 2,
        "a token may mint at most one grace sibling: {}",
        ok.len()
    );
    assert_eq!(
        ok.len() + reused,
        8,
        "every response is a rotation or reuse, never a 5xx: {:?}",
        all.iter().map(|r| r.status).collect::<Vec<_>>()
    );
    let cookies: std::collections::HashSet<String> =
        ok.iter().map(|r| r.refresh_cookie().unwrap()).collect();
    assert_eq!(
        cookies.len(),
        ok.len(),
        "every successful rotation got its own token"
    );
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(DISTINCT family_id) FROM refresh_tokens WHERE user_id = '{}'",
            a.user_id
        ))
        .await,
        1
    );
    // a reuse was detected inside the burst, and reuse revokes the WHOLE family: every token, including the ones the burst's successes
    // were handed, is dead, and replaying the stale token afterwards is reuse again (service.rotate_refresh_token: `UPDATE refresh_tokens
    // SET revoked = true WHERE family_id = :fam`)
    if reused > 0 {
        assert!(
            revoked_flags(&env, &a.user_id).await.iter().all(|r| *r),
            "after a reuse no token of the family is live"
        );
        for r in &ok {
            assert_eq!(
                env.refresh_with(&r.refresh_cookie().unwrap()).await.status,
                401,
                "a token handed out during the burst is dead"
            );
        }
    }
    let replay = env.refresh_with(&a.refresh).await;
    assert_eq!(
        (replay.status, replay.json()["code"].clone()),
        (401, json!("reused"))
    );
    assert!(revoked_flags(&env, &a.user_id).await.iter().all(|r| *r));
}

// ── logout and sessions ──────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn logout_revokes_the_family_clears_the_cookie_and_does_not_bump_the_authz_version() {
    let env = Env::new().await;
    let a = env.signup("Acme", "user@acme.example.com").await;
    let av = authz_version(&env, &a.user_id).await;
    let r = env
        .post("/auth/logout", None, json!({"token": a.refresh}))
        .await;
    assert_eq!(r.status, 204);
    let cookie = r
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join(";");
    assert!(
        cookie.contains("refresh_token=") && cookie.contains("Max-Age=0"),
        "{cookie}"
    );
    assert_eq!(revoked_flags(&env, &a.user_id).await, vec![true]);
    assert_eq!(env.refresh_with(&a.refresh).await.status, 401);
    assert_eq!(
        authz_version(&env, &a.user_id).await,
        av,
        "an ordinary logout does not bump"
    );
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM audit_log WHERE action = 'auth.logout'")
            .await,
        1
    );
    // logout without any token is still 204 (idempotent)
    assert_eq!(env.post("/auth/logout", None, json!({})).await.status, 204);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn sessions_can_be_listed_revoked_individually_and_in_bulk_and_only_by_their_owner() {
    let env = Env::new().await;
    let a = env.signup("Acme", "user@acme.example.com").await;
    let b = env.login_account("user@acme.example.com").await; // a second device
    let c = env.login_account("user@acme.example.com").await; // a third
    let list = env.get("/auth/sessions", Some(&a.access)).await.json();
    assert_eq!(list.as_array().unwrap().len(), 3);
    let fam_b: String = env.scalar_str(&format!(
        "SELECT family_id::text FROM refresh_tokens WHERE user_id = '{}' ORDER BY issued_at DESC OFFSET 1 LIMIT 1", a.user_id)).await.unwrap();
    // someone else's session id is a 404 for me, and nothing changes
    let other = env.signup("Other", "other@acme.example.com").await;
    let r = env
        .send(
            "DELETE",
            &format!("/auth/sessions/{fam_b}"),
            Some(&other.access),
            None,
            &[],
        )
        .await;
    assert_eq!(r.status, 404);
    let r = env
        .send(
            "DELETE",
            &format!("/auth/sessions/{fam_b}"),
            Some(&a.access),
            None,
            &[],
        )
        .await;
    assert_eq!(r.status, 204, "{}", r.text());
    assert_eq!(
        env.get("/auth/sessions", Some(&a.access))
            .await
            .json()
            .as_array()
            .unwrap()
            .len(),
        2
    );
    // Python `revoke_family_by_id` matches the family's rows whether or not they are already revoked, so a repeat is 204 too;
    // only a family that does not exist (or is not yours) is 404.
    assert_eq!(
        env.send(
            "DELETE",
            &format!("/auth/sessions/{fam_b}"),
            Some(&a.access),
            None,
            &[]
        )
        .await
        .status,
        204,
        "repeat"
    );
    let unknown = Uuid::new_v4();
    assert_eq!(
        env.send(
            "DELETE",
            &format!("/auth/sessions/{unknown}"),
            Some(&a.access),
            None,
            &[]
        )
        .await
        .status,
        404,
        "unknown family"
    );
    // revoke-others keeps the named one
    let keep: String = env.scalar_str(&format!(
        "SELECT family_id::text FROM refresh_tokens WHERE user_id = '{}' AND NOT revoked ORDER BY issued_at LIMIT 1", a.user_id)).await.unwrap();
    let r = env
        .post(
            "/auth/sessions/revoke-others",
            Some(&a.access),
            json!({"currentSessionId": keep}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().as_array().unwrap().len(), 1);
    assert_eq!(
        env.get("/auth/sessions", Some(&a.access))
            .await
            .json()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        env.refresh_with(&c.refresh).await.status,
        401,
        "a revoked device cannot refresh"
    );
    assert_eq!(
        env.refresh_with(&a.refresh).await.status,
        200,
        "the kept one still can"
    );
    let _ = b;
}

// ── access-token verification ────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn bearer_verification_rejects_missing_garbage_foreign_and_expired_tokens() {
    let env = Env::new().await;
    let a = env.signup("Acme", "user@acme.example.com").await;
    assert_eq!(env.get("/auth/me", Some(&a.access)).await.status, 200);
    assert_eq!(env.get("/auth/me", None).await.status, 401);
    assert_eq!(env.get("/auth/me", Some("garbage")).await.status, 401);
    let mut parts: Vec<&str> = a.access.split('.').collect();
    parts[2] = "AAAA";
    assert_eq!(
        env.get("/auth/me", Some(&parts.join("."))).await.status,
        401,
        "tampered signature"
    );
    // expired (beyond the 30 s leeway)
    let roles = vec!["org_admin".to_owned()];
    let mut req = auth_svc::keys::MintRequest::new(&a.user_id, &a.org_id, &roles, "u");
    req.ttl_seconds = Some(-120);
    req.authz_version = Some(1);
    let (expired, _) = env.state.keys.mint(&req).unwrap();
    assert_eq!(env.get("/auth/me", Some(&expired)).await.status, 401);
    // the JWKS endpoint publishes the verifying key
    let jwks = env.get("/.well-known/jwks.json", None).await.json();
    assert_eq!(jwks["keys"][0]["alg"], "EdDSA");
    assert_eq!(jwks["keys"][0]["crv"], "Ed25519");
}

// ── password change / reset ──────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn changing_the_password_needs_the_current_one_revokes_every_session_and_bumps_the_authz_version()
 {
    let env = Env::new().await;
    let a = env.signup("Acme", "user@acme.example.com").await;
    let second = env.login_account("user@acme.example.com").await;
    let wrong = env
        .post(
            "/auth/password/change",
            Some(&a.access),
            json!({"currentPassword": "nope-nope-1A!", "newPassword": "New-Passw0rd-Long-1!"}),
        )
        .await;
    assert_eq!(wrong.status, 401, "{}", wrong.text());
    assert_eq!(
        env.scalar_i64("SELECT failed_login_count FROM identities")
            .await,
        1,
        "a wrong current password counts toward the lockout"
    );
    let av = authz_version(&env, &a.user_id).await;
    let ok = env
        .post(
            "/auth/password/change",
            Some(&a.access),
            json!({"currentPassword": PASSWORD, "newPassword": "New-Passw0rd-Long-1!"}),
        )
        .await;
    assert_eq!(ok.status, 204, "{}", ok.text());
    assert!(
        authz_version(&env, &a.user_id).await > av,
        "a security revocation bumps"
    );
    assert_eq!(env.refresh_with(&a.refresh).await.status, 401);
    assert_eq!(
        env.refresh_with(&second.refresh).await.status,
        401,
        "every session of the identity is revoked"
    );
    assert_eq!(
        env.login("user@acme.example.com", PASSWORD).await.status,
        401
    );
    assert_eq!(
        env.login("user@acme.example.com", "New-Passw0rd-Long-1!")
            .await
            .status,
        200
    );
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM audit_log WHERE action = 'password.changed'")
            .await,
        1
    );
    // a weak new password is refused
    let weak = env
        .post(
            "/auth/password/change",
            Some(&a.access),
            json!({"currentPassword": "New-Passw0rd-Long-1!", "newPassword": "alllowercase"}),
        )
        .await;
    assert!(weak.status == 422 || weak.status == 400, "{}", weak.status);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_forgot_and_reset_flow_is_non_enumerating_single_use_and_revokes_sessions() {
    let env = Env::new().await;
    let a = env.signup("Acme", "user@acme.example.com").await;
    let known = env
        .post(
            "/auth/password/forgot",
            None,
            json!({"email": "user@acme.example.com"}),
        )
        .await;
    let unknown = env
        .post(
            "/auth/password/forgot",
            None,
            json!({"email": "nobody@acme.example.com"}),
        )
        .await;
    assert_eq!((known.status, unknown.status), (202, 202));
    assert_eq!(known.json(), unknown.json(), "no account oracle");
    assert_eq!(
        env.scalar_i64(
            "SELECT count(*) FROM outbox WHERE payload->>'type' = 'password.reset.requested'"
        )
        .await,
        1,
        "mail only for the real account"
    );
    let url = env.scalar_str("SELECT payload->>'resetUrl' FROM outbox WHERE payload->>'type' = 'password.reset.requested'").await.unwrap();
    let token = url.split("token=").nth(1).unwrap().to_owned();
    assert_eq!(
        env.get(&format!("/auth/password/reset/verify?token={token}"), None)
            .await
            .json()["valid"],
        true
    );
    assert_eq!(
        env.get("/auth/password/reset/verify?token=bogus", None)
            .await
            .json()["valid"],
        false
    );
    let weak = env
        .post(
            "/auth/password/reset",
            None,
            json!({"token": token, "password": "alllowercase"}),
        )
        .await;
    assert!(weak.status >= 400, "{}", weak.status);
    let ok = env
        .post(
            "/auth/password/reset",
            None,
            json!({"token": token, "password": "Reset-Passw0rd-Long-1!"}),
        )
        .await;
    assert_eq!(ok.status, 204, "{}", ok.text());
    let reuse = env
        .post(
            "/auth/password/reset",
            None,
            json!({"token": token, "password": "Another-Passw0rd-1!"}),
        )
        .await;
    assert!(
        reuse.status >= 400 && reuse.status < 500,
        "a reset token is single-use: {}",
        reuse.status
    );
    assert_eq!(
        env.refresh_with(&a.refresh).await.status,
        401,
        "sessions are revoked by a reset"
    );
    assert_eq!(
        env.login("user@acme.example.com", PASSWORD).await.status,
        401
    );
    assert_eq!(
        env.login("user@acme.example.com", "Reset-Passw0rd-Long-1!")
            .await
            .status,
        200
    );
}
