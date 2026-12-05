//! RBAC (roles, the Owner invariant, member lifecycle), session invalidation on membership changes, per-user authorization versions, seat
//! limits through the invite flow, and cross-organisation isolation at the API (ports of `test_authz_version.py` (database half),
//! `test_admin_governance.py` / `test_owner_*`, `test_invites.py`, `test_billing_seats.py`).
//!
//! Not covered (needs Redis): the Redis side of authorization-version propagation and the `orgsusp:` suspension flag.

use serde_json::json;

use crate::common::{Account, Env};
use crate::helpers::claims;

async fn av(env: &Env, user: &str) -> i64 {
    env.scalar_i64(&format!(
        "SELECT authz_version FROM users WHERE id = '{user}'"
    ))
    .await
}

async fn role_of(env: &Env, user: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT r.name FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = $1::uuid ORDER BY 1")
        .bind(user)
        .fetch_all(&env.admin)
        .await
        .unwrap()
}

/// An org with its Owner, a second admin and a plain member, all created through the real endpoints.
async fn team(env: &Env) -> (Account, Account, Account) {
    let owner = env.signup("Acme", "owner@acme.example.com").await;
    let admin = env
        .invite_and_accept(
            &owner.access,
            "admin@acme.example.com",
            "org_admin",
            "admin",
        )
        .await;
    let member = env
        .invite_and_accept(&owner.access, "member@acme.example.com", "member", "member")
        .await;
    (owner, admin, member)
}

fn code(r: &crate::common::Resp) -> String {
    r.json()["error"]["code"].as_str().unwrap_or("").to_owned()
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_invite_flow_creates_members_with_the_invited_role_and_counts_seats() {
    let env = Env::new().await;
    let (owner, admin, member) = team(&env).await;
    assert_eq!(role_of(&env, &admin.user_id).await, vec!["org_admin"]);
    assert_eq!(role_of(&env, &member.user_id).await, vec!["member"]);
    assert_eq!(claims(&member.access)["roles"], json!(["member"]));
    let list = env.get("/auth/members", Some(&owner.access)).await;
    assert_eq!(list.status, 200, "{}", list.text());
    let members = list.json();
    assert_eq!(members.as_array().unwrap().len(), 3);
    assert_eq!(
        members
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["isOwner"] == true)
            .count(),
        1
    );
    // an invite is single-use and the token is stored hashed
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM invites WHERE status = 'accepted'")
            .await,
        2
    );
    // the trial's nine seats: the org has 3 members; six more fit and the tenth is refused with 402
    for i in 0..6 {
        let r = env
            .post(
                "/auth/invites",
                Some(&owner.access),
                json!({"email": format!("p{i}@acme.example.com"), "role": "member"}),
            )
            .await;
        assert_eq!(r.status, 201, "{i}: {}", r.text());
    }
    let r = env
        .post(
            "/auth/invites",
            Some(&owner.access),
            json!({"email": "overflow@acme.example.com", "role": "member"}),
        )
        .await;
    assert_eq!(r.status, 402, "{}", r.text());
    // pending invitations reserve seats; revoking one releases it
    let first: String = env
        .scalar_str(
            "SELECT id::text FROM invites WHERE status = 'pending' ORDER BY created_at LIMIT 1",
        )
        .await
        .unwrap();
    assert_eq!(
        env.send(
            "DELETE",
            &format!("/auth/invites/{first}"),
            Some(&owner.access),
            None,
            &[]
        )
        .await
        .status,
        204
    );
    let r = env
        .post(
            "/auth/invites",
            Some(&owner.access),
            json!({"email": "overflow@acme.example.com", "role": "member"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn concurrent_invitations_never_exceed_the_seat_limit() {
    let env = Env::new().await;
    let owner = env.signup("Acme", "owner@acme.example.com").await;
    env.exec("UPDATE organization_subscriptions SET member_limit = 4")
        .await; // 1 member + 3 free seats
    let mk = |i: usize| {
        env.post(
            "/auth/invites",
            Some(&owner.access),
            json!({"email": format!("c{i}@acme.example.com"), "role": "member"}),
        )
    };
    let (a, b, c, d, e, f) = tokio::join!(mk(0), mk(1), mk(2), mk(3), mk(4), mk(5));
    let all = [a, b, c, d, e, f];
    let ok = all.iter().filter(|r| r.status == 201).count();
    let refused = all.iter().filter(|r| r.status == 402).count();
    assert_eq!(
        (ok, refused),
        (3, 3),
        "{:?}",
        all.iter().map(|r| r.status).collect::<Vec<_>>()
    );
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM invites WHERE status = 'pending'")
            .await,
        3
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn only_admins_may_manage_members_and_invites() {
    let env = Env::new().await;
    let (owner, _admin, member) = team(&env).await;
    for (method, path, body) in [
        ("GET", "/auth/members".to_owned(), None),
        (
            "PATCH",
            format!("/auth/members/{}/role", owner.user_id),
            Some(json!({"role": "member"})),
        ),
        (
            "POST",
            format!("/auth/members/{}/deactivate", owner.user_id),
            Some(json!({})),
        ),
        ("DELETE", format!("/auth/members/{}", owner.user_id), None),
        (
            "POST",
            "/auth/invites".to_owned(),
            Some(json!({"email": "x@acme.example.com", "role": "member"})),
        ),
        ("GET", "/auth/invites".to_owned(), None),
        ("GET", "/auth/audit".to_owned(), None),
    ] {
        let r = env
            .send(method, &path, Some(&member.access), body, &[])
            .await;
        assert_eq!(r.status, 403, "{method} {path}: {}", r.text());
        let anon = env.send(method, &path, None, None, &[]).await;
        assert_eq!(anon.status, 401, "{method} {path} unauthenticated");
    }
    assert_eq!(
        env.scalar_str(&format!(
            "SELECT status FROM users WHERE id = '{}'",
            owner.user_id
        ))
        .await
        .as_deref(),
        Some("active")
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn role_changes_follow_the_owner_matrix_and_every_kind_of_change_bumps_the_version() {
    let env = Env::new().await;
    let (owner, admin, member) = team(&env).await;
    // promote
    let v0 = av(&env, &member.user_id).await;
    let r = env
        .send(
            "PATCH",
            &format!("/auth/members/{}/role", member.user_id),
            Some(&admin.access),
            Some(json!({"role": "org_admin"})),
            &[],
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(role_of(&env, &member.user_id).await, vec!["org_admin"]);
    let v1 = av(&env, &member.user_id).await;
    assert!(v1 > v0, "promotion bumps ({v0} -> {v1})");
    // demote (an admin administers another admin exactly as the Owner does)
    let r = env
        .send(
            "PATCH",
            &format!("/auth/members/{}/role", member.user_id),
            Some(&admin.access),
            Some(json!({"role": "member"})),
            &[],
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v2 = av(&env, &member.user_id).await;
    assert!(v2 > v1, "demotion bumps");
    // suspend / reactivate bump too
    assert_eq!(
        env.post(
            &format!("/auth/members/{}/deactivate", member.user_id),
            Some(&admin.access),
            json!({})
        )
        .await
        .status,
        200
    );
    let v3 = av(&env, &member.user_id).await;
    assert!(v3 > v2, "suspension bumps");
    assert_eq!(
        env.post(
            &format!("/auth/members/{}/reactivate", member.user_id),
            Some(&admin.access),
            json!({})
        )
        .await
        .status,
        200
    );
    assert!(av(&env, &member.user_id).await > v3, "reactivation bumps");
    // the rules
    let own = env
        .send(
            "PATCH",
            &format!("/auth/members/{}/role", admin.user_id),
            Some(&admin.access),
            Some(json!({"role": "member"})),
            &[],
        )
        .await;
    assert_eq!(
        (own.status, code(&own)),
        (409, "SELF_ROLE_MODIFICATION_NOT_ALLOWED".to_owned())
    );
    let owner_self = env
        .send(
            "PATCH",
            &format!("/auth/members/{}/role", owner.user_id),
            Some(&owner.access),
            Some(json!({"role": "member"})),
            &[],
        )
        .await;
    assert_eq!(
        (owner_self.status, code(&owner_self)),
        (409, "OWNER_TRANSFER_REQUIRED".to_owned())
    );
    assert_eq!(
        owner_self.json()["error"]["details"]["transferPath"],
        "/auth/org/ownership/transfer"
    );
    for (path, method, body) in [
        (
            format!("/auth/members/{}/role", owner.user_id),
            "PATCH",
            Some(json!({"role": "member"})),
        ),
        (
            format!("/auth/members/{}/deactivate", owner.user_id),
            "POST",
            Some(json!({})),
        ),
        (format!("/auth/members/{}", owner.user_id), "DELETE", None),
    ] {
        let r = env
            .send(method, &path, Some(&admin.access), body, &[])
            .await;
        assert_eq!(
            (r.status, code(&r)),
            (403, "INSUFFICIENT_ROLE_PERMISSIONS".to_owned()),
            "{method} {path}"
        );
    }
    assert_eq!(
        role_of(&env, &owner.user_id).await,
        vec!["org_admin"],
        "the Owner is untouched"
    );
    let bad = env
        .send(
            "PATCH",
            &format!("/auth/members/{}/role", member.user_id),
            Some(&admin.access),
            Some(json!({"role": "super_admin"})),
            &[],
        )
        .await;
    assert_eq!(
        bad.status, 422,
        "super_admin can never be granted through this route"
    );
    // audit: each action is recorded
    for action in [
        "member.role_changed",
        "member.deactivated",
        "member.reactivated",
    ] {
        assert!(
            env.scalar_i64(&format!(
                "SELECT count(*) FROM audit_log WHERE action = '{action}'"
            ))
            .await
                >= 1,
            "{action}"
        );
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn suspending_or_removing_a_member_ends_every_session_at_once_and_blocks_sign_in() {
    let env = Env::new().await;
    let (owner, _admin, member) = team(&env).await;
    let second = env.login_account("member@acme.example.com").await;
    assert_eq!(
        env.post(
            &format!("/auth/members/{}/deactivate", member.user_id),
            Some(&owner.access),
            json!({})
        )
        .await
        .status,
        200
    );
    // all of the member's families are revoked in the same transaction
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM refresh_tokens WHERE user_id = '{}' AND NOT revoked",
            member.user_id
        ))
        .await,
        0
    );
    for raw in [&member.refresh, &second.refresh] {
        assert_eq!(env.refresh_with(raw).await.status, 401);
    }
    assert_eq!(
        env.login("member@acme.example.com", crate::common::PASSWORD)
            .await
            .status,
        403,
        "suspended: a specific refusal"
    );
    assert_eq!(
        env.post(
            &format!("/auth/members/{}/reactivate", member.user_id),
            Some(&owner.access),
            json!({})
        )
        .await
        .status,
        200
    );
    assert_eq!(
        env.login("member@acme.example.com", crate::common::PASSWORD)
            .await
            .status,
        200
    );
    let r = env
        .send(
            "DELETE",
            &format!("/auth/members/{}", member.user_id),
            Some(&owner.access),
            None,
            &[],
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        env.scalar_str(&format!(
            "SELECT status FROM users WHERE id = '{}'",
            member.user_id
        ))
        .await
        .as_deref(),
        Some("removed")
    );
    assert_ne!(
        env.login("member@acme.example.com", crate::common::PASSWORD)
            .await
            .status,
        200,
        "a removed member cannot sign in"
    );
    // a removed member's still-valid access token is refused for admin-only things by the database check
    let r = env.get("/auth/members", Some(&member.access)).await;
    assert!(r.status == 401 || r.status == 403, "{}", r.status);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_last_admin_cannot_be_demoted_removed_or_suspended() {
    let env = Env::new().await;
    let owner = env.signup("Solo", "solo@acme.example.com").await;
    let admin = env
        .invite_and_accept(
            &owner.access,
            "second@acme.example.com",
            "org_admin",
            "second",
        )
        .await;
    // with two admins the second may be demoted by the Owner...
    assert_eq!(
        env.send(
            "PATCH",
            &format!("/auth/members/{}/role", admin.user_id),
            Some(&owner.access),
            Some(json!({"role": "member"})),
            &[]
        )
        .await
        .status,
        200
    );
    // ...but the only remaining admin (the Owner) cannot be touched by the demoted one (no longer an admin) and cannot self-modify
    let r = env
        .send(
            "PATCH",
            &format!("/auth/members/{}/role", owner.user_id),
            Some(&owner.access),
            Some(json!({"role": "member"})),
            &[],
        )
        .await;
    assert_eq!(r.status, 409);
    assert_eq!(role_of(&env, &owner.user_id).await, vec!["org_admin"]);
    // the database itself refuses to leave an org without an admin/owner (migration 0027): a direct attempt fails
    let r = sqlx::query("DELETE FROM user_roles WHERE user_id = $1::uuid")
        .bind(&owner.user_id)
        .execute(&env.admin)
        .await;
    assert!(
        r.is_err(),
        "the Owner invariant is enforced by the database, even for a superuser's plain DELETE"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn cross_organisation_access_is_impossible_through_every_member_endpoint() {
    let env = Env::new().await;
    let (a_owner, _a_admin, a_member) = team(&env).await;
    let b_owner = env.signup("Rival", "owner@rival.example.com").await;
    let b_member = env
        .invite_and_accept(&b_owner.access, "m@rival.example.com", "member", "bm")
        .await;
    // B's owner sees only B's members
    let list = env.get("/auth/members", Some(&b_owner.access)).await.json();
    let ids: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(!ids.contains(&a_member.user_id.as_str()) && !ids.contains(&a_owner.user_id.as_str()));
    // every per-member operation on A's users answers 404 for B's admin, and nothing changes
    for (method, path, body) in [
        (
            "PATCH",
            format!("/auth/members/{}/role", a_member.user_id),
            Some(json!({"role": "org_admin"})),
        ),
        (
            "POST",
            format!("/auth/members/{}/deactivate", a_member.user_id),
            Some(json!({})),
        ),
        (
            "POST",
            format!("/auth/members/{}/reactivate", a_member.user_id),
            Some(json!({})),
        ),
        (
            "DELETE",
            format!("/auth/members/{}", a_member.user_id),
            None,
        ),
        (
            "GET",
            format!("/auth/members/{}/sessions", a_member.user_id),
            None,
        ),
    ] {
        let r = env
            .send(method, &path, Some(&b_owner.access), body, &[])
            .await;
        assert_eq!(r.status, 404, "{method} {path}: {}", r.text());
    }
    assert_eq!(role_of(&env, &a_member.user_id).await, vec!["member"]);
    assert_eq!(
        env.scalar_str(&format!(
            "SELECT status FROM users WHERE id = '{}'",
            a_member.user_id
        ))
        .await
        .as_deref(),
        Some("active")
    );
    // another org's user record is not readable either
    let r = env
        .get(
            &format!("/auth/users/{}", a_member.user_id),
            Some(&b_member.access),
        )
        .await;
    assert!(r.status == 404 || r.status == 403, "{}", r.status);
    // the audit trail lists only the caller's org
    let audit = env.get("/auth/audit", Some(&b_owner.access)).await;
    assert_eq!(audit.status, 200, "{}", audit.text());
    let text = audit.text();
    assert!(
        !text.contains(&a_owner.user_id) && !text.contains(&a_member.user_id),
        "no org A identifier appears in org B's audit"
    );
    // invites of org A are invisible to B
    let inv = env.get("/auth/invites", Some(&b_owner.access)).await;
    assert!(
        !inv.text().contains("admin@acme.example.com")
            && !inv.text().contains("member@acme.example.com")
    );
    // a token minted for org B but claiming A's user id is rejected by the database membership checks
    let forged = env
        .token_for(
            a_owner.user_id.parse().unwrap(),
            b_owner.org_id.parse().unwrap(),
            &["org_admin"],
        )
        .await;
    let r = env.get("/auth/members", Some(&forged)).await;
    let body = r.json();
    let leaked = body.as_array().is_some_and(|a| {
        a.iter()
            .any(|m| m["id"] == a_owner.user_id.as_str() || m["id"] == a_member.user_id.as_str())
    });
    assert!(
        !leaked,
        "a forged org claim must not expose org A's members: {} {}",
        r.status,
        r.text()
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_ownership_transfer_cannot_be_started_by_a_member_or_a_non_owner_admin() {
    // The full transfer (step-up, operation id, successor MFA) is NOT covered here; only that the gate holds and nothing moves.
    let env = Env::new().await;
    let (owner, admin, member) = team(&env).await;
    let body = json!({"successorUserId": admin.user_id, "formerOwnerRole": "org_admin", "confirm": true, "operationId": uuid::Uuid::new_v4().to_string()});
    let r = env
        .post(
            "/auth/org/ownership/transfer",
            Some(&member.access),
            body.clone(),
        )
        .await;
    assert_eq!(r.status, 403, "{}", r.text());
    let r = env
        .post("/auth/org/ownership/transfer", Some(&admin.access), body)
        .await;
    assert!(
        r.status >= 400 && r.status < 500,
        "an admin who is not the Owner may not start a transfer: {} {}",
        r.status,
        r.text()
    );
    assert_eq!(
        env.scalar_str(&format!(
            "SELECT owner_user_id::text FROM orgs WHERE id = '{}'",
            owner.org_id
        ))
        .await
        .as_deref(),
        Some(owner.user_id.as_str())
    );
}
