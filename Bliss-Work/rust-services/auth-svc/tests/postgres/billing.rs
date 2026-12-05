//! AEIV webhook receiver, event inbox, feed recovery, snapshot-on-return, hand-over and status, and the interplay with complimentary
//! grants, against a real Postgres, driven by an in-process AEIV (port of `test_aeiv_billing.py`).

use auth_svc::{aeiv, dbx, feed};
use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use uuid::Uuid;

use crate::common::{API_KID, API_SECRET, DAY, EVENT_KID, EVENT_SECRET, Env, Snap};
use crate::complimentary::{ent, grant};

pub async fn org(env: &Env) -> Uuid {
    env.seed_org("Acme", 0, false).await
}

pub struct SubRow {
    pub status: String,
    pub limit: i32,
    pub plan: Option<String>,
    pub grants_access: bool,
    pub last_payment: Option<String>,
    pub last_version: i32,
    pub aeiv_sub: Option<String>,
    pub grant_id: Option<Uuid>,
}

type SubRowTuple = (
    String,
    i32,
    Option<String>,
    bool,
    Option<String>,
    i32,
    Option<String>,
    Option<Uuid>,
);

pub async fn sub(env: &Env, org: Uuid) -> SubRow {
    let r: SubRowTuple = sqlx::query_as(
        "SELECT subscription_status, member_limit, plan_type, grants_access, last_payment_reference, last_event_version, \
         aeiv_subscription_id, complimentary_grant_id FROM organization_subscriptions WHERE org_id = $1",
    )
    .bind(org)
    .fetch_one(&env.admin)
    .await
    .unwrap();
    SubRow {
        status: r.0,
        limit: r.1,
        plan: r.2,
        grants_access: r.3,
        last_payment: r.4,
        last_version: r.5,
        aeiv_sub: r.6,
        grant_id: r.7,
    }
}

pub async fn event_status(env: &Env, event_id: &str) -> String {
    env.scalar_str(&format!(
        "SELECT processing_status FROM billing_events WHERE event_id = '{event_id}'"
    ))
    .await
    .unwrap_or_else(|| "<none>".into())
}

pub async fn n_events(env: &Env) -> i64 {
    env.scalar_i64("SELECT count(*) FROM billing_events").await
}

/// Activate through the real webhook.
pub async fn activate(env: &Env, org: Uuid, snap: Snap) {
    let s = env.aeiv.snapshot(&org.to_string(), snap);
    let mut data = s;
    data["payment"] = json!({"reference": "pay_1"});
    let r = env
        .webhook(&env.aeiv.event("subscription.activated", data))
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
}

pub fn claims_of(url: &str) -> (Value, String) {
    let tok = url.split("session=").nth(1).expect("session=").to_owned();
    let payload = tok.split('.').nth(1).unwrap();
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .unwrap();
    (serde_json::from_slice(&raw).unwrap(), tok)
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn monthly_activation_sets_limit_dates_and_state() {
    let env = Env::new().await;
    let o = org(&env).await;
    activate(
        &env,
        o,
        Snap {
            qty: 12,
            ..Snap::default()
        },
    )
    .await;
    let s = sub(&env, o).await;
    assert_eq!(
        (s.status.as_str(), s.limit, s.plan.as_deref()),
        ("ACTIVE", 12, Some("monthly"))
    );
    assert!(s.grants_access && s.last_payment.as_deref() == Some("pay_1") && s.last_version == 1);
    let days = env
        .scalar_i64(&format!("SELECT (current_period_end > now() + interval '29 days')::int FROM organization_subscriptions WHERE org_id = '{o}'"))
        .await;
    assert_eq!(days, 1);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn annual_activation() {
    let env = Env::new().await;
    let o = org(&env).await;
    activate(
        &env,
        o,
        Snap {
            plan: "annual",
            qty: 25,
            end: 365 * DAY,
            ..Snap::default()
        },
    )
    .await;
    let s = sub(&env, o).await;
    assert_eq!(
        (s.plan.as_deref(), s.limit, s.status.as_str()),
        (Some("annual"), 25, "ACTIVE")
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn bad_signatures_get_401_and_store_nothing() {
    for case in ["bad_sig", "tampered", "wrong_key", "stale_t", "unknown_kid"] {
        let env = Env::new().await;
        let o = org(&env).await;
        let ev = env.aeiv.event(
            "subscription.activated",
            env.aeiv.snapshot(&o.to_string(), Snap::default()),
        );
        let (mut raw, mut h) = env.aeiv.sign(&ev);
        match case {
            "bad_sig" => {
                let sig = h.iter_mut().find(|(k, _)| k == "X-AEIV-Signature").unwrap();
                let n = sig.1.len();
                sig.1.replace_range(n - 4.., "0000");
            }
            "tampered" => {
                raw = String::from_utf8(raw)
                    .unwrap()
                    .replace("\"quantity\":10", "\"quantity\":99")
                    .into_bytes();
            }
            "wrong_key" => {
                (raw, h) = env
                    .aeiv
                    .sign_with(&ev, &"x".repeat(40), EVENT_KID, None, None)
            }
            "stale_t" => {
                let t = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs() as i64
                    - 400;
                (raw, h) = env
                    .aeiv
                    .sign_with(&ev, EVENT_SECRET, EVENT_KID, Some(t), None);
            }
            _ => h.iter_mut().find(|(k, _)| k == "X-AEIV-Key-Id").unwrap().1 = "nope".into(),
        }
        let r = env.webhook_raw(raw, h).await;
        assert_eq!(r.status, 401, "{case}");
        assert_eq!(r.json(), json!({"error": "unauthorized"}), "{case}");
        assert_eq!(n_events(&env).await, 0, "{case}");
        assert_eq!(sub(&env, o).await.status, "TRIAL_ACTIVE", "{case}");
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn duplicate_event_is_a_noop_200() {
    let env = Env::new().await;
    let o = org(&env).await;
    let ev = env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(&o.to_string(), Snap::default()),
    );
    assert_eq!(env.webhook(&ev).await.status, 200);
    let before = env
        .scalar_str(&format!(
            "SELECT updated_at::text FROM organization_subscriptions WHERE org_id = '{o}'"
        ))
        .await;
    assert_eq!(env.webhook(&ev).await.status, 200);
    assert_eq!(n_events(&env).await, 1);
    let after = env
        .scalar_str(&format!(
            "SELECT updated_at::text FROM organization_subscriptions WHERE org_id = '{o}'"
        ))
        .await;
    assert_eq!(before, after);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn out_of_order_events_converge_and_the_old_one_is_stale() {
    let env = Env::new().await;
    let o = org(&env).await;
    let r = o.to_string();
    let v1 = env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &r,
            Snap {
                version: 1,
                qty: 10,
                ..Snap::default()
            },
        ),
    );
    let v2 = env.aeiv.event(
        "subscription.updated",
        env.aeiv.snapshot(
            &r,
            Snap {
                version: 2,
                qty: 14,
                ..Snap::default()
            },
        ),
    );
    env.webhook(&v2).await; // newer arrives first
    env.webhook(&v1).await; // delayed older one
    let s = sub(&env, o).await;
    assert_eq!((s.limit, s.last_version), (14, 2));
    assert_eq!(
        event_status(&env, v1["id"].as_str().unwrap()).await,
        "stale"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn unknown_organization_is_orphaned_but_answered_200() {
    let env = Env::new().await;
    let ev = env.aeiv.event(
        "subscription.activated",
        env.aeiv
            .snapshot(&Uuid::new_v4().to_string(), Snap::default()),
    );
    assert_eq!(env.webhook(&ev).await.status, 200);
    assert_eq!(
        event_status(&env, ev["id"].as_str().unwrap()).await,
        "orphaned"
    );
    let ev2 = env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot("not-a-uuid", Snap::default()),
    );
    assert_eq!(env.webhook(&ev2).await.status, 200);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_second_live_subscription_is_a_conflict_and_never_overwrites() {
    let env = Env::new().await;
    let o = org(&env).await;
    activate(
        &env,
        o,
        Snap {
            qty: 10,
            ..Snap::default()
        },
    )
    .await;
    let other = env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &o.to_string(),
            Snap {
                sub: "sub_B",
                qty: 50,
                ..Snap::default()
            },
        ),
    );
    assert_eq!(env.webhook(&other).await.status, 200);
    let s = sub(&env, o).await;
    assert_eq!((s.aeiv_sub.as_deref(), s.limit), (Some("sub_A"), 10));
    assert_eq!(
        event_status(&env, other["id"].as_str().unwrap()).await,
        "conflict"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_ended_subscription_is_replaced_and_versions_reset() {
    let env = Env::new().await;
    let o = org(&env).await;
    let r = o.to_string();
    let ended = |v, st, g| Snap {
        version: v,
        status: st,
        grants: g,
        start: -60 * DAY,
        end: -30 * DAY,
        ..Snap::default()
    };
    env.webhook(&env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(&r, ended(7, "active", true)),
    ))
    .await;
    env.webhook(&env.aeiv.event(
        "subscription.expired",
        env.aeiv.snapshot(&r, ended(8, "expired", false)),
    ))
    .await;
    let new = env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &r,
            Snap {
                sub: "sub_B",
                version: 1,
                qty: 20,
                ..Snap::default()
            },
        ),
    );
    env.webhook(&new).await;
    let s = sub(&env, o).await;
    assert_eq!(
        (
            s.aeiv_sub.as_deref(),
            s.limit,
            s.last_version,
            s.status.as_str()
        ),
        (Some("sub_B"), 20, 1, "ACTIVE")
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn failed_payment_past_due_keeps_access_until_suspension() {
    let env = Env::new().await;
    let o = org(&env).await;
    let r = o.to_string();
    env.webhook(&env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &r,
            Snap {
                start: -29 * DAY,
                end: DAY,
                ..Snap::default()
            },
        ),
    ))
    .await;
    env.webhook(&env.aeiv.event(
        "subscription.payment_failed",
        env.aeiv.snapshot(
            &r,
            Snap {
                version: 2,
                status: "past_due",
                start: -29 * DAY,
                end: DAY,
                ..Snap::default()
            },
        ),
    ))
    .await;
    assert_eq!(sub(&env, o).await.status, "PAST_DUE");
    assert!(ent(&env, o).await.access);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn renewal_extends_the_period_and_a_renewal_during_suspension_restores_and_cancels_deletion()
{
    let env = Env::new().await;
    let o = org(&env).await;
    let r = o.to_string();
    env.webhook(&env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &r,
            Snap {
                start: -25 * DAY,
                end: 5 * DAY,
                ..Snap::default()
            },
        ),
    ))
    .await;
    assert_eq!(sub(&env, o).await.status, "RENEWAL_DUE");
    let mut renewed = env.aeiv.snapshot(
        &r,
        Snap {
            version: 2,
            start: 5 * DAY,
            end: 35 * DAY,
            ..Snap::default()
        },
    );
    renewed["payment"] = json!({"reference": "pay_2"});
    env.webhook(&env.aeiv.event("subscription.renewed", renewed))
        .await;
    let s = sub(&env, o).await;
    assert_eq!(
        (s.status.as_str(), s.last_payment.as_deref()),
        ("ACTIVE", Some("pay_2"))
    );

    // suspension: a second org whose paid period ended 3 days ago
    let o2 = org(&env).await;
    let r2 = o2.to_string();
    env.webhook(&env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &r2,
            Snap {
                sub: "sub_C",
                start: -33 * DAY,
                end: -3 * DAY,
                ..Snap::default()
            },
        ),
    ))
    .await;
    {
        let mut tx = dbx::begin_bypass(&env.state.db).await.unwrap();
        aeiv::recompute(&env.state, &mut tx, &r2, "test", None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(sub(&env, o2).await.status, "SUSPENDED");
    assert_eq!(
        env.scalar_str(&format!(
            "SELECT status FROM organization_deletion_jobs WHERE org_id = '{o2}'"
        ))
        .await
        .as_deref(),
        Some("scheduled")
    );
    env.webhook(&env.aeiv.event(
        "subscription.renewed",
        env.aeiv.snapshot(
            &r2,
            Snap {
                sub: "sub_C",
                version: 2,
                start: -3 * DAY,
                end: 27 * DAY,
                ..Snap::default()
            },
        ),
    ))
    .await;
    assert_eq!(sub(&env, o2).await.status, "ACTIVE");
    assert_eq!(
        env.scalar_str(&format!(
            "SELECT status FROM organization_deletion_jobs WHERE org_id = '{o2}'"
        ))
        .await
        .as_deref(),
        Some("cancelled")
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_refund_is_recorded_without_changing_state() {
    let env = Env::new().await;
    let o = org(&env).await;
    activate(&env, o, Snap::default()).await;
    let ev = env.aeiv.event(
        "subscription.refunded",
        env.aeiv.snapshot(
            &o.to_string(),
            Snap {
                version: 2,
                ..Snap::default()
            },
        ),
    );
    assert_eq!(env.webhook(&ev).await.status, 200);
    assert_eq!(sub(&env, o).await.status, "ACTIVE");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn missed_webhooks_are_recovered_through_the_event_feed() {
    let env = Env::new().await;
    let o = org(&env).await;
    let r = o.to_string();
    env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &r,
            Snap {
                version: 1,
                qty: 10,
                ..Snap::default()
            },
        ),
    ); // never POSTed
    env.aeiv.event(
        "subscription.updated",
        env.aeiv.snapshot(
            &r,
            Snap {
                version: 2,
                qty: 15,
                ..Snap::default()
            },
        ),
    );
    assert_eq!(feed::pull_events(&env.state).await.unwrap(), 2);
    let s = sub(&env, o).await;
    assert_eq!((s.limit, s.status.as_str()), (15, "ACTIVE"));
    assert_eq!(
        feed::pull_events(&env.state).await.unwrap(),
        0,
        "idempotent"
    );
    assert_eq!(
        env.aeiv.bad_signature_seen(),
        0,
        "our pull signatures verify under the Appendix A rules"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn snapshot_on_return_applies_through_the_same_path() {
    let env = Env::new().await;
    let o = org(&env).await;
    env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &o.to_string(),
            Snap {
                version: 3,
                qty: 11,
                ..Snap::default()
            },
        ),
    );
    let out = aeiv::pull_snapshot(&env.state, &o.to_string())
        .await
        .unwrap()
        .expect("a snapshot");
    assert_eq!(out.status, "processed");
    assert_eq!(sub(&env, o).await.limit, 11);
    let again = aeiv::pull_snapshot(&env.state, &o.to_string())
        .await
        .unwrap()
        .unwrap();
    assert!(
        again.status == "processed" || again.status == "stale",
        "{}",
        again.status
    );
    assert_eq!(sub(&env, o).await.limit, 11);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn signed_but_unparseable_body_is_stored_and_answered_200() {
    let env = Env::new().await;
    let ev = json!({"id": format!("evt_{}", "9".repeat(26)), "type": "subscription.activated"});
    let (raw, h) = env
        .aeiv
        .sign_with(&ev, EVENT_SECRET, EVENT_KID, None, Some("{not json"));
    let r = env.webhook_raw(raw, h).await;
    assert_eq!(r.status, 200);
    assert_eq!(n_events(&env).await, 1);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_processing_failure_is_stored_answered_200_and_retried_to_completion() {
    // Stands in for the Python monkeypatched `_apply` failure: the event row is made un-appliable by a CHECK-violating
    // member limit, then the row is repaired and the retry worker (`process_pending`) completes it.
    let env = Env::new().await;
    let o = org(&env).await;
    env.exec("ALTER TABLE organization_subscriptions ADD CONSTRAINT itest_block CHECK (member_limit <> 77)").await;
    let ev = env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &o.to_string(),
            Snap {
                qty: 77,
                ..Snap::default()
            },
        ),
    );
    assert_eq!(
        env.webhook(&ev).await.status,
        200,
        "stored; a processing failure is not AEIV's problem"
    );
    let row: (String, i32) =
        sqlx::query_as("SELECT processing_status, retry_count FROM billing_events")
            .fetch_one(&env.admin)
            .await
            .unwrap();
    assert_eq!(row.0, "failed");
    assert!(row.1 >= 1);
    env.exec("ALTER TABLE organization_subscriptions DROP CONSTRAINT itest_block; UPDATE billing_events SET next_retry_at = now() - interval '1 minute'").await;
    assert_eq!(aeiv::process_pending(&env.state, 200).await.unwrap(), 1);
    assert_eq!(sub(&env, o).await.status, "ACTIVE");
}

// ── hand-over and status ─────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_admin_gets_a_signed_handover_url_and_a_token_row() {
    for (purpose, path) in [
        ("checkout", "/billing/blisswork?"),
        ("manage", "/billing/blisswork/manage?"),
    ] {
        let env = Env::new().await;
        let acct = env.signup("Acme Ltd", "admin@acme.example.com").await;
        let r = env
            .post(
                "/auth/billing/handover",
                Some(&acct.access),
                json!({"purpose": purpose}),
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.text());
        let url = r.json()["url"].as_str().unwrap().to_owned();
        assert!(
            url.starts_with(&format!("https://aeivinternational.com{path}")),
            "{url}"
        );
        let (c, tok) = claims_of(&url);
        assert_eq!(
            (
                c["purpose"].as_str(),
                c["org_id"].as_str(),
                c["kid"].as_str()
            ),
            (Some(purpose), Some(acct.org_id.as_str()), Some(API_KID))
        );
        assert_eq!(c["exp"].as_i64().unwrap() - c["iat"].as_i64().unwrap(), 600);
        assert_eq!(c["admin_email"], "admin@acme.example.com");
        assert_eq!(
            c["return_url"],
            "https://app.test.invalid/app/settings/billing?billing=return"
        );
        // signed with the FIRST API key: HMAC-SHA256 over "aeiv-session-v1." + payload segment (Appendix A.1), base64url without padding
        let mut parts = tok.split('.');
        let (_v, payload, sig) = (
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
        );
        let mut mac = Hmac::<Sha256>::new_from_slice(API_SECRET.as_bytes()).unwrap();
        mac.update(format!("aeiv-session-v1.{payload}").as_bytes());
        assert_eq!(
            sig,
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()),
            "signed with the first API key"
        );
        assert_eq!(c["v"], 1);
        let row: (String, String, String) =
            sqlx::query_as("SELECT purpose, org_id::text, jti FROM billing_handover_tokens")
                .fetch_one(&env.admin)
                .await
                .unwrap();
        assert_eq!(
            row,
            (
                purpose.to_owned(),
                acct.org_id.clone(),
                c["jti"].as_str().unwrap().to_owned()
            )
        );
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_non_admin_member_and_a_forged_admin_claim_cannot_get_a_handover() {
    let env = Env::new().await;
    let o = org(&env).await;
    let (member, member_token) = env.seed_role_user(o, "member").await;
    let r = env
        .post(
            "/auth/billing/handover",
            Some(&member_token),
            json!({"purpose": "checkout"}),
        )
        .await;
    assert_eq!(r.status, 403);
    // the token says org_admin, the database says member
    let forged = env.token_for(member, o, &["org_admin"]).await;
    let r = env
        .post(
            "/auth/billing/handover",
            Some(&forged),
            json!({"purpose": "manage"}),
        )
        .await;
    assert_eq!(r.status, 403);
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM billing_handover_tokens")
            .await,
        0
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_suspended_org_admin_can_still_reach_the_handover_and_status_and_members_see_a_minimal_view()
 {
    let env = Env::new().await;
    let acct = env.signup("Acme Ltd", "admin@acme.example.com").await;
    env.exec(&format!("UPDATE organization_subscriptions SET trial_ends_at = now() - interval '4 days' WHERE org_id = '{}'", acct.org_id)).await;
    let r = env
        .post(
            "/auth/billing/handover",
            Some(&acct.access),
            json!({"purpose": "checkout"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let st = env
        .get("/auth/billing/status", Some(&acct.access))
        .await
        .json();
    assert_eq!(
        (
            st["access"].clone(),
            st["status"].clone(),
            st["billedBy"].clone()
        ),
        (json!(false), json!("SUSPENDED"), json!("AEIV Global"))
    );
    // NOTE: the 403 ORG_SUSPENDED gate for other admin routes reads the Redis `orgsusp:` flag (Python and Rust alike, fail-open), which this
    // suite has no Redis to publish; it is therefore NOT asserted here (see the report's uncovered list).
    // a plain member of a fresh org sees only {status, access, isAdmin}
    let o = org(&env).await;
    let (_, mt) = env.seed_role_user(o, "member").await;
    let st = env.get("/auth/billing/status", Some(&mt)).await.json();
    let mut keys: Vec<&str> = st.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["access", "isAdmin", "status"]);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn return_refresh_pulls_the_aeiv_snapshot_server_side() {
    let env = Env::new().await;
    let acct = env.signup("Acme Ltd", "admin@acme.example.com").await;
    env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &acct.org_id,
            Snap {
                version: 2,
                qty: 18,
                ..Snap::default()
            },
        ),
    ); // never delivered
    let r = env
        .post("/auth/billing/refresh", Some(&acct.access), json!({}))
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["applied"], true);
    let st = env
        .get("/auth/billing/status", Some(&acct.access))
        .await
        .json();
    assert_eq!(
        (st["status"].as_str(), st["memberLimit"].as_i64()),
        (Some("ACTIVE"), Some(18))
    );
    assert!(st["periodStart"].is_string() && st["periodEnd"].is_string());
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn handover_without_configured_keys_is_503_with_a_machine_readable_code() {
    let env = Env::with(vec![("AEIV_API_SECRETS", "")]).await;
    let acct = env.signup("Acme Ltd", "admin@acme.example.com").await;
    let r = env
        .post(
            "/auth/billing/handover",
            Some(&acct.access),
            json!({"purpose": "checkout"}),
        )
        .await;
    assert_eq!(r.status, 503);
    assert_eq!(r.json()["error"]["code"], "BILLING_NOT_CONFIGURED");
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM billing_handover_tokens")
            .await,
        0
    );
}

// ── complimentary grants vs AEIV ─────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_live_complimentary_grant_is_not_overwritten_by_an_aeiv_event() {
    let env = Env::new().await;
    let o = org(&env).await;
    let (g, _) = grant(&env, o, 10).await.unwrap();
    let ev = env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &o.to_string(),
            Snap {
                qty: 3,
                ..Snap::default()
            },
        ),
    );
    assert_eq!(
        env.webhook(&ev).await.status,
        200,
        "AEIV is never given a 4xx to park"
    );
    let (st, err): (String, Option<String>) =
        sqlx::query_as("SELECT processing_status, error FROM billing_events")
            .fetch_one(&env.admin)
            .await
            .unwrap();
    assert_eq!(st, "conflict");
    assert!(err.unwrap_or_default().contains(&g.id));
    let s = sub(&env, o).await;
    assert_eq!(
        (
            s.limit,
            s.aeiv_sub.clone(),
            s.grant_id.map(|u| u.to_string())
        ),
        (10, None, Some(g.id))
    );
    assert_eq!(s.status, "ACTIVE");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_paid_subscription_takes_over_once_the_grant_has_ended() {
    let env = Env::new().await;
    let o = org(&env).await;
    let (g, _) = grant(&env, o, 10).await.unwrap();
    env.exec(&format!("UPDATE organization_subscriptions SET current_period_end = now() - interval '1 day' WHERE org_id = '{o}'")).await;
    let ev = env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &o.to_string(),
            Snap {
                qty: 25,
                ..Snap::default()
            },
        ),
    );
    assert_eq!(env.webhook(&ev).await.status, 200);
    let s = sub(&env, o).await;
    assert_eq!(
        (
            s.aeiv_sub.as_deref(),
            s.limit,
            s.grant_id,
            s.status.as_str()
        ),
        (Some("sub_A"), 25, None, "ACTIVE")
    );
    assert_eq!(
        env.scalar_str(&format!(
            "SELECT status FROM complimentary_grants WHERE id = '{}'",
            g.id
        ))
        .await
        .as_deref(),
        Some("expired")
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn handover_is_refused_while_a_grant_is_live_and_status_shows_it_to_admins_only() {
    let env = Env::new().await;
    let acct = env.signup("Acme Ltd", "admin@acme.example.com").await;
    let org: Uuid = acct.org_id.parse().unwrap();
    grant(&env, org, 10).await.unwrap();
    for purpose in ["checkout", "manage"] {
        let r = env
            .post(
                "/auth/billing/handover",
                Some(&acct.access),
                json!({"purpose": purpose}),
            )
            .await;
        assert_eq!(r.status, 409);
        assert_eq!(r.json()["error"]["code"], "COMPLIMENTARY_ACTIVE");
    }
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM billing_handover_tokens")
            .await,
        0,
        "no token minted, no checkout"
    );
    let st = env
        .get("/auth/billing/status", Some(&acct.access))
        .await
        .json();
    assert_eq!(
        (
            st["status"].as_str(),
            st["subscriptionType"].as_str(),
            st["planType"].as_str()
        ),
        (Some("ACTIVE"), Some("COMPLIMENTARY"), Some("annual"))
    );
    assert_eq!(
        (
            st["memberLimit"].as_i64(),
            st["activeMembers"].as_i64(),
            st["availableSeats"].as_i64()
        ),
        (Some(10), Some(1), Some(9))
    );
    assert_eq!(
        (
            st["paymentStatus"].clone(),
            st["paymentAmountMinor"].clone(),
            st["autoRenew"].clone()
        ),
        (json!("NOT_REQUIRED"), json!(0), json!(false))
    );
    assert!(
        st["nextBillingDate"].is_null()
            && st["cancelAtPeriodEnd"] == json!(false)
            && st["billedBy"] == "AEIV Global"
    );
    let (_, mt) = env.seed_role_user(org, "member").await;
    let mst = env.get("/auth/billing/status", Some(&mt)).await.json();
    assert_eq!(mst.as_object().unwrap().len(), 3);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn trial_and_paid_orgs_report_their_own_type_and_no_payment_fields() {
    let env = Env::new().await;
    let acct = env.signup("Acme Ltd", "admin@acme.example.com").await;
    let st = env
        .get("/auth/billing/status", Some(&acct.access))
        .await
        .json();
    assert_eq!(st["subscriptionType"], "TRIAL");
    assert!(st.get("paymentStatus").is_none());
    env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(&acct.org_id, Snap::default()),
    );
    aeiv::pull_snapshot(&env.state, &acct.org_id).await.unwrap();
    let st = env
        .get("/auth/billing/status", Some(&acct.access))
        .await
        .json();
    assert_eq!(st["subscriptionType"], "PAID");
    assert!(st.get("paymentStatus").is_none());
}
