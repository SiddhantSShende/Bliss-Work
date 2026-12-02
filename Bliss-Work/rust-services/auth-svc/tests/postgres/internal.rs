//! The service-to-service endpoints, over real HTTP against a real Postgres: the entitlement endpoint messaging-svc's external-mail
//! worker calls, the org-admins endpoint notification-svc calls, and their shared `X-Internal-Token` check (ports of
//! `test_internal_org_entitlement.py`, whose SQL was stubbed in Python, and `test_internal_org_admins.py`).

use serde_json::json;
use uuid::Uuid;

use crate::common::{DAY, Env, INTERNAL_TOKEN};
use crate::complimentary::{advance, grant};

fn ent_path(org: impl std::fmt::Display) -> String {
    format!("/internal/v1/orgs/{org}/entitlement")
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn reports_plan_subscription_type_and_not_suspended() {
    let env = Env::new().await;
    let org = env.seed_org("Acme", 1, false).await;
    let r = env.internal_get(&ent_path(org), Some(INTERNAL_TOKEN)).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        r.json(),
        json!({"orgId": org.to_string(), "plan": "free", "suspended": false, "subscriptionType": "TRIAL", "access": true})
    );
    env.exec(&format!(
        "UPDATE orgs SET plan = 'enterprise' WHERE id = '{org}'"
    ))
    .await;
    let r = env.internal_get(&ent_path(org), Some(INTERNAL_TOKEN)).await;
    assert_eq!(r.json()["plan"], "enterprise");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn every_suspension_state_reads_as_suspended() {
    let env = Env::new().await;
    let org = env.seed_org("Acme", 1, false).await;
    for state in ["SUSPENDED", "DELETION_PENDING", "DELETED"] {
        env.exec(&format!("UPDATE organization_subscriptions SET subscription_status = '{state}' WHERE org_id = '{org}'")).await;
        let r = env.internal_get(&ent_path(org), Some(INTERNAL_TOKEN)).await;
        assert_eq!(r.json()["suspended"], true, "{state}");
    }
    env.exec(&format!("UPDATE organization_subscriptions SET subscription_status = 'ACTIVE' WHERE org_id = '{org}'")).await;
    assert_eq!(
        env.internal_get(&ent_path(org), Some(INTERNAL_TOKEN))
            .await
            .json()["suspended"],
        false
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn it_reports_the_billing_entitlement_not_the_retired_plan_label() {
    let env = Env::new().await;
    // COMPLIMENTARY, access true
    let comp = env.seed_org("Comp", 2, true).await;
    grant(&env, comp, 10).await.unwrap();
    let j = env
        .internal_get(&ent_path(comp), Some(INTERNAL_TOKEN))
        .await
        .json();
    assert_eq!(
        (
            j["subscriptionType"].clone(),
            j["access"].clone(),
            j["plan"].clone()
        ),
        (json!("COMPLIMENTARY"), json!(true), json!("free"))
    );
    // PAID, access true
    let paid = env.seed_org("Paid", 2, false).await;
    env.exec(&format!(
        "UPDATE organization_subscriptions SET aeiv_subscription_id = 'sub_X', aeiv_status = 'active', grants_access = true, plan_type = 'monthly', \
         member_limit = 10, subscription_status = 'ACTIVE', current_period_start = now(), current_period_end = now() + interval '30 days' WHERE org_id = '{paid}'"
    ))
    .await;
    let j = env
        .internal_get(&ent_path(paid), Some(INTERNAL_TOKEN))
        .await
        .json();
    assert_eq!(
        (j["subscriptionType"].clone(), j["access"].clone()),
        (json!("PAID"), json!(true))
    );
    // PAID whose period ended long ago: access false
    advance(&env, paid, 400 * DAY).await;
    let j = env
        .internal_get(&ent_path(paid), Some(INTERNAL_TOKEN))
        .await
        .json();
    assert_eq!(
        (j["subscriptionType"].clone(), j["access"].clone()),
        (json!("PAID"), json!(false))
    );
    // an expired trial: still TRIAL, access false after the recovery window
    let trial = env.seed_org("Trial", 1, false).await;
    advance(&env, trial, 20 * DAY).await;
    let j = env
        .internal_get(&ent_path(trial), Some(INTERNAL_TOKEN))
        .await
        .json();
    assert_eq!(
        (j["subscriptionType"].clone(), j["access"].clone()),
        (json!("TRIAL"), json!(false))
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_missing_subscription_row_defaults_safely_and_self_heals() {
    let env = Env::new().await;
    let org = env.seed_org("Old", 1, false).await;
    env.exec(&format!(
        "DELETE FROM organization_subscriptions WHERE org_id = '{org}'"
    ))
    .await;
    let r = env.internal_get(&ent_path(org), Some(INTERNAL_TOKEN)).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(
        r.json(),
        json!({"orgId": org.to_string(), "plan": "free", "suspended": false, "subscriptionType": "TRIAL", "access": true})
    );
    assert_eq!(
        env.scalar_i64(&format!(
            "SELECT count(*) FROM organization_subscriptions WHERE org_id = '{org}'"
        ))
        .await,
        1
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_unknown_org_is_404_not_free_and_a_malformed_id_is_400() {
    let env = Env::new().await;
    let r = env
        .internal_get(&ent_path(Uuid::new_v4()), Some(INTERNAL_TOKEN))
        .await;
    assert_eq!(r.status, 404);
    let r = env
        .internal_get(&ent_path("nope"), Some(INTERNAL_TOKEN))
        .await;
    assert_eq!(r.status, 400);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_internal_token_is_required_and_compared_exactly() {
    let env = Env::new().await;
    let org = env.seed_org("Acme", 1, false).await;
    let long = format!("{INTERNAL_TOKEN}x");
    for tok in [None, Some(""), Some("wrong"), Some(long.as_str())] {
        let r = env.internal_get(&ent_path(org), tok).await;
        assert_eq!(r.status, 401, "{tok:?}");
    }
    for path in [
        format!("/internal/v1/orgs/{org}/admins"),
        format!("/internal/audit/verify/{org}"),
        format!("/internal/users/{}", Uuid::new_v4()),
    ] {
        assert_eq!(
            env.internal_get(&path, Some("wrong")).await.status,
            401,
            "{path}"
        );
        assert_eq!(env.internal_get(&path, None).await.status, 401, "{path}");
    }
    // The public bearer path is NOT a substitute
    let acct = env.signup("Real Org", "a@real.example.com").await;
    let r = env
        .send("GET", &ent_path(org), Some(&acct.access), None, &[])
        .await;
    assert_eq!(r.status, 401);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn with_no_token_configured_every_caller_is_refused_even_with_an_empty_header() {
    let env = Env::with(vec![("AUTH_INTERNAL_TOKEN", "")]).await;
    let org = env.seed_org("Acme", 1, false).await;
    for tok in [None, Some(""), Some("anything")] {
        assert_eq!(
            env.internal_get(&ent_path(org), tok).await.status,
            401,
            "{tok:?}"
        );
    }
}

// ── /internal/v1/orgs/{id}/admins ────────────────────────────────────────────

async fn add_user(env: &Env, org: Uuid, username: &str, role: Option<&str>, status: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, org_id, username, password_hash, status, removed_at) \
         VALUES ($1, $2, $3, 'x', $4, CASE WHEN $4 = 'removed' THEN now() ELSE NULL END)",
    )
    .bind(id)
    .bind(org)
    .bind(username)
    .bind(status)
    .execute(&env.admin)
    .await
    .unwrap();
    if let Some(role) = role {
        sqlx::query("INSERT INTO user_roles (user_id, role_id, org_id) SELECT $1, id, $2 FROM roles WHERE name = $3")
            .bind(id)
            .bind(org)
            .bind(role)
            .execute(&env.admin)
            .await
            .unwrap();
    }
    id
}

async fn admins(env: &Env, org: Uuid) -> Vec<String> {
    let r = env
        .internal_get(
            &format!("/internal/v1/orgs/{org}/admins"),
            Some(INTERNAL_TOKEN),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    r.json()["adminUserIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_admins_endpoint_returns_only_current_active_admins_per_org() {
    let env = Env::new().await;
    let a = env.seed_org("A", 0, false).await;
    let b = env.seed_org("B", 0, false).await;
    let live = add_user(&env, a, "live", Some("org_admin"), "active").await;
    add_user(&env, a, "member", Some("member"), "active").await;
    add_user(&env, a, "gone", Some("org_admin"), "removed").await;
    add_user(&env, a, "demoted", Some("member"), "active").await;
    let b_admin = add_user(&env, b, "b-admin", Some("org_admin"), "active").await;
    assert_eq!(admins(&env, a).await, vec![live.to_string()]);
    assert_eq!(
        admins(&env, b).await,
        vec![b_admin.to_string()],
        "cross-org isolation"
    );
    let lonely = env.seed_org("Lonely", 0, false).await;
    add_user(&env, lonely, "lonely", Some("member"), "active").await;
    assert!(admins(&env, lonely).await.is_empty());
}
