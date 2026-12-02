//! AEIV-hosted donations: the hand-over token route, the donation webhook events stored then forwarded to billing-svc, and the
//! reconciliation of pending donations by the sync job, against a real Postgres with in-process AEIV and billing-svc fakes
//! (port of the integration half of `test_donation_flow.py`; the pure token-claims tests are unit-tested in `donation.rs`).

use auth_svc::billing_sync;
use auth_svc::feed;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::billing::{claims_of, event_status, n_events, org, sub};
use crate::common::{API_KID, EVENT_KID, EVENT_SECRET, Env, Snap, iso};
use crate::complimentary::grant;

const PAID_AT: &str = "2027-01-15T08:00:05.000Z";

fn dsnap(donation_id: &str, org: &str, status: &str, version: i64, refunded: i64) -> Value {
    json!({"donation_id": donation_id, "aeiv_order_id": "ord_01J8Z3TESTVEC7R0000000000Q", "status": status, "amount_minor": 2500,
           "currency": "USD", "amount_refunded_minor": refunded, "payment_reference": "pay_TESTVECTOR0002", "paid_at": PAID_AT,
           "organization_ref": org, "user_ref": "user_9", "version": version})
}

fn record(id: &str, org: &str, user: &str, amount: i64) -> Value {
    json!({"id": id, "orgId": org, "userId": user, "provider": "aeiv", "status": "pending", "amountMinor": amount, "currency": "USD"})
}

fn pending(id: &str, org: &str) -> Value {
    json!({"id": id, "orgId": org, "userId": "u", "provider": "aeiv", "status": "pending", "amountMinor": 2500, "currency": "USD"})
}

async fn tokens(env: &Env, purpose: &str) -> i64 {
    env.scalar_i64(&format!(
        "SELECT count(*) FROM billing_handover_tokens WHERE purpose = '{purpose}'"
    ))
    .await
}

const HANDOVER: &str = "/auth/billing/donations/handover";

// ── the hand-over route ──────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_member_gets_a_signed_url_to_the_hosted_donation_page_with_the_amount_from_billing_svc() {
    let env = Env::new().await;
    let acct = env.signup("Acme", "donor@acme.example.com").await;
    let did = Uuid::new_v4().to_string();
    env.billing
        .set_record(&did, record(&did, &acct.org_id, &acct.user_id, 2550));
    // the browser cannot choose the amount, currency or org
    let r = env
        .post(HANDOVER, Some(&acct.access), json!({"donationId": did, "amountMinor": 100_000_000, "amount_minor": 9, "currency": "EUR", "orgId": Uuid::new_v4().to_string()}))
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let body = r.json();
    let url = body["url"].as_str().unwrap();
    assert!(
        url.starts_with("https://aeivinternational.com/billing/blisswork/donate?session=v1."),
        "{url}"
    );
    assert_eq!(
        (body["origin"].as_str(), body["expiresIn"].as_i64()),
        (Some("https://aeivinternational.com"), Some(600))
    );
    let (c, _tok) = claims_of(url);
    assert_eq!(c["purpose"], "donation");
    assert_eq!(
        (
            c["donation_id"].as_str(),
            c["amount_minor"].as_i64(),
            c["currency"].as_str()
        ),
        (Some(did.as_str()), Some(2550), Some("USD"))
    );
    assert_eq!(
        (
            c["org_id"].as_str(),
            c["admin_user_id"].as_str(),
            c["kid"].as_str()
        ),
        (
            Some(acct.org_id.as_str()),
            Some(acct.user_id.as_str()),
            Some(API_KID)
        )
    );
    assert_eq!(
        c["return_url"],
        "https://app.test.invalid/app/settings?donation=return"
    );
    let row: (String, String, Option<String>, String) = sqlx::query_as(
        "SELECT purpose, org_id::text, donation_id::text, jti FROM billing_handover_tokens",
    )
    .fetch_one(&env.admin)
    .await
    .unwrap();
    assert_eq!(
        row,
        (
            "donation".into(),
            acct.org_id.clone(),
            Some(did.clone()),
            c["jti"].as_str().unwrap().into()
        )
    );
    // a fresh token for the same donation is allowed and has its own jti
    let r2 = env
        .post(HANDOVER, Some(&acct.access), json!({"donationId": did}))
        .await;
    assert_eq!(r2.status, 200);
    assert_ne!(
        claims_of(r2.json()["url"].as_str().unwrap()).0["jti"],
        c["jti"]
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn someone_elses_unknown_or_unpayable_donation_gets_no_token() {
    let env = Env::new().await;
    let acct = env.signup("Acme", "donor@acme.example.com").await;
    for (case, status) in [("other_user", 404), ("other_org", 404), ("unknown", 404)] {
        let did = Uuid::new_v4().to_string();
        let mut rec = record(&did, &acct.org_id, &acct.user_id, 2500);
        match case {
            "other_user" => rec["userId"] = json!(Uuid::new_v4().to_string()),
            "other_org" => rec["orgId"] = json!(Uuid::new_v4().to_string()),
            _ => {}
        }
        if case != "unknown" {
            env.billing.set_record(&did, rec);
        }
        assert_eq!(
            env.post(HANDOVER, Some(&acct.access), json!({"donationId": did}))
                .await
                .status,
            status,
            "{case}"
        );
    }
    for over in [
        ("status", "completed"),
        ("status", "refunded"),
        ("status", "disputed"),
        ("provider", "razorpay"),
    ] {
        let did = Uuid::new_v4().to_string();
        let mut rec = record(&did, &acct.org_id, &acct.user_id, 2500);
        rec[over.0] = json!(over.1);
        env.billing.set_record(&did, rec);
        let r = env
            .post(HANDOVER, Some(&acct.access), json!({"donationId": did}))
            .await;
        assert!(
            r.status == 409 && r.text().contains("DONATION_NOT_PAYABLE"),
            "{over:?}: {} {}",
            r.status,
            r.text()
        );
    }
    assert_eq!(tokens(&env, "donation").await, 0);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_suspended_user_a_bad_id_billing_svc_down_and_missing_configuration_all_refuse_without_a_token()
 {
    let env = Env::new().await;
    let owner = env.signup("Acme", "owner@acme.example.com").await;
    let acct = env
        .invite_and_accept(&owner.access, "donor@acme.example.com", "member", "donor")
        .await;
    let did = Uuid::new_v4().to_string();
    env.billing
        .set_record(&did, record(&did, &acct.org_id, &acct.user_id, 2500));
    assert_eq!(
        env.post(
            HANDOVER,
            Some(&acct.access),
            json!({"donationId": "not-a-uuid"})
        )
        .await
        .status,
        422
    );
    env.billing.set_down(true);
    assert_eq!(
        env.post(HANDOVER, Some(&acct.access), json!({"donationId": did}))
            .await
            .status,
        502,
        "billing-svc down is a 502, not a token"
    );
    env.billing.set_down(false);
    // a suspended member: the database is asked, not the JWT claim
    env.exec(&format!(
        "UPDATE users SET status = 'suspended' WHERE id = '{}'",
        acct.user_id
    ))
    .await;
    assert_eq!(
        env.post(HANDOVER, Some(&acct.access), json!({"donationId": did}))
            .await
            .status,
        403
    );
    assert_eq!(tokens(&env, "donation").await, 0);
    // not configured: no AEIV secrets, or no billing-svc
    for (k, v) in [("AEIV_API_SECRETS", ""), ("BILLING_INTERNAL_BASE", "")] {
        let env = Env::with(vec![(k, v)]).await;
        let acct = env.signup("Acme", "donor@acme.example.com").await;
        let did = Uuid::new_v4().to_string();
        env.billing
            .set_record(&did, record(&did, &acct.org_id, &acct.user_id, 2500));
        let r = env
            .post(HANDOVER, Some(&acct.access), json!({"donationId": did}))
            .await;
        assert_eq!(r.status, 503, "{k}: {}", r.text());
        assert!(
            r.text().contains("DONATION_NOT_CONFIGURED")
                || r.text().contains("BILLING_NOT_CONFIGURED"),
            "{}",
            r.text()
        );
        assert_eq!(
            env.get("/auth/billing/donations/availability", Some(&acct.access))
                .await
                .json(),
            json!({"available": false})
        );
        assert_eq!(tokens(&env, "donation").await, 0);
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn disabling_new_donations_keeps_webhooks_reconciliation_and_subscriptions_live() {
    let env = Env::with(vec![("DONATIONS_ENABLED", "false")]).await;
    let acct = env.signup("Acme", "admin@acme.example.com").await;
    let did = Uuid::new_v4().to_string();
    env.billing
        .set_record(&did, record(&did, &acct.org_id, &acct.user_id, 2500));
    assert_eq!(
        env.get("/auth/billing/donations/availability", Some(&acct.access))
            .await
            .json(),
        json!({"available": false})
    );
    assert_eq!(
        env.post(HANDOVER, Some(&acct.access), json!({"donationId": did}))
            .await
            .status,
        503
    );
    assert_eq!(
        env.post(
            "/auth/billing/handover",
            Some(&acct.access),
            json!({"purpose": "checkout"})
        )
        .await
        .status,
        200
    );
    assert_eq!(tokens(&env, "donation").await, 0);
    let paid = env
        .aeiv
        .event("donation.paid", dsnap(&did, &acct.org_id, "paid", 1, 0));
    let partial = env.aeiv.event(
        "donation.partially_refunded",
        dsnap(&did, &acct.org_id, "partially_refunded", 2, 500),
    );
    assert_eq!(env.webhook(&paid).await.status, 200);
    let pid = Uuid::new_v4().to_string();
    env.billing.set_pending(vec![pending(&pid, &acct.org_id)]);
    env.aeiv
        .set_donation(&pid, dsnap(&pid, &acct.org_id, "paid", 1, 0));
    assert_eq!(billing_sync::run(&env.state).await, 0);
    let handled: Vec<(Option<String>, String)> = env
        .billing
        .applies()
        .iter()
        .map(|a| {
            (
                a["eventType"].as_str().map(str::to_owned),
                a["trigger"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(handled[0], (Some("donation.paid".into()), "event".into()));
    assert!(
        handled.contains(&(Some("donation.partially_refunded".into()), "event".into())),
        "the feed replays the missed event: {handled:?}"
    );
    assert!(handled.contains(&(None, "pull".into())));
    assert_eq!(
        event_status(&env, partial["id"].as_str().unwrap()).await,
        "processed"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn handover_requests_are_rate_limited_per_user() {
    let env = Env::new().await;
    let acct = env.signup("Acme", "donor@acme.example.com").await;
    let did = Uuid::new_v4().to_string();
    env.billing
        .set_record(&did, record(&did, &acct.org_id, &acct.user_id, 2500));
    let mut codes = vec![];
    for _ in 0..12 {
        codes.push(
            env.post(HANDOVER, Some(&acct.access), json!({"donationId": did}))
                .await
                .status,
        );
    }
    assert_eq!(&codes[..10], &[200; 10]);
    assert!(codes[10..].iter().all(|c| *c == 429), "{codes:?}");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_database_ties_a_donation_id_to_the_donation_purpose_only() {
    let env = Env::new().await;
    let o = org(&env).await;
    let admin = Uuid::new_v4();
    for (purpose, donation, ok) in [
        ("donation", Some(Uuid::new_v4()), true),
        ("donation", None, false),
        ("checkout", Some(Uuid::new_v4()), false),
        ("manage", None, true),
    ] {
        let r = sqlx::query("INSERT INTO billing_handover_tokens (jti, org_id, admin_id, purpose, donation_id) VALUES ($1, $2, $3, $4, $5)")
            .bind(Uuid::new_v4().simple().to_string())
            .bind(o)
            .bind(admin)
            .bind(purpose)
            .bind(donation)
            .execute(&env.admin)
            .await;
        assert_eq!(r.is_ok(), ok, "{purpose} {donation:?}");
    }
}

// ── donation events: store, then forward ─────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_signed_donation_event_is_stored_then_forwarded_unchanged_and_a_duplicate_is_forwarded_once()
 {
    let env = Env::new().await;
    let o = org(&env).await.to_string();
    let data = dsnap(&Uuid::new_v4().to_string(), &o, "paid", 1, 0);
    let ev = env.aeiv.event("donation.paid", data.clone());
    let r = env.webhook(&ev).await;
    assert_eq!((r.status, r.json()), (200, json!({"received": true})));
    assert_eq!(
        event_status(&env, ev["id"].as_str().unwrap()).await,
        "processed"
    );
    assert_eq!(
        env.billing.applies(),
        vec![
            json!({"trigger": "event", "data": data, "eventId": ev["id"], "eventType": "donation.paid"})
        ]
    );
    let stored: (String, Option<i32>, Option<String>, String) = sqlx::query_as(
        "SELECT event_type, version, organization_ref, signature_status FROM billing_events",
    )
    .fetch_one(&env.admin)
    .await
    .unwrap();
    assert_eq!(
        stored,
        (
            "donation.paid".into(),
            Some(1),
            Some(o.clone()),
            "verified".into()
        )
    );
    assert_eq!(env.webhook(&ev).await.status, 200);
    assert_eq!((n_events(&env).await, env.billing.applies().len()), (1, 1));
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_donation_event_with_a_bad_signature_or_timestamp_is_401_and_stores_and_forwards_nothing()
{
    for case in [
        "bad_sig",
        "tampered",
        "wrong_key",
        "stale_t",
        "future_t",
        "unknown_kid",
    ] {
        let env = Env::new().await;
        let o = org(&env).await.to_string();
        let ev = env.aeiv.event_opt(
            "donation.paid",
            dsnap(&Uuid::new_v4().to_string(), &o, "paid", 1, 0),
            false,
        );
        let (mut raw, mut h) = env.aeiv.sign(&ev);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        match case {
            "bad_sig" => {
                let s = h.iter_mut().find(|(k, _)| k == "X-AEIV-Signature").unwrap();
                let n = s.1.len();
                s.1.replace_range(n - 4.., "0000");
            }
            "tampered" => {
                raw = String::from_utf8(raw)
                    .unwrap()
                    .replace("\"amount_minor\":2500", "\"amount_minor\":1")
                    .into_bytes()
            }
            "wrong_key" => {
                (raw, h) = env
                    .aeiv
                    .sign_with(&ev, &"x".repeat(40), EVENT_KID, None, None)
            }
            "stale_t" => {
                (raw, h) = env
                    .aeiv
                    .sign_with(&ev, EVENT_SECRET, EVENT_KID, Some(now - 301), None)
            }
            "future_t" => {
                (raw, h) = env
                    .aeiv
                    .sign_with(&ev, EVENT_SECRET, EVENT_KID, Some(now + 301), None)
            }
            _ => h.iter_mut().find(|(k, _)| k == "X-AEIV-Key-Id").unwrap().1 = "nope".into(),
        }
        let r = env.webhook_raw(raw, h).await;
        assert_eq!(
            (r.status, r.json()),
            (401, json!({"error": "unauthorized"})),
            "{case}"
        );
        assert_eq!(n_events(&env).await, 0, "{case}");
        assert!(env.billing.applies().is_empty(), "{case}");
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_second_event_key_is_accepted_during_rotation() {
    let secrets = format!("{EVENT_KID}:{EVENT_SECRET},av2:{}", "n".repeat(40));
    let env = Env::with(vec![(
        "AEIV_EVENT_SECRETS",
        Box::leak(secrets.into_boxed_str()),
    )])
    .await;
    let o = org(&env).await.to_string();
    let did = Uuid::new_v4().to_string();
    let ev = env
        .aeiv
        .event("donation.paid", dsnap(&did, &o, "paid", 1, 0));
    let (raw, h) = env.aeiv.sign_with(&ev, &"n".repeat(40), "av2", None, None);
    assert_eq!(env.webhook_raw(raw, h).await.status, 200);
    let ev2 = env
        .aeiv
        .event("donation.refunded", dsnap(&did, &o, "refunded", 2, 2500));
    assert_eq!(env.webhook(&ev2).await.status, 200);
    assert_eq!(env.billing.applies().len(), 2);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn with_billing_svc_down_the_event_is_stored_acknowledged_and_retried_to_completion() {
    let env = Env::new().await;
    let o = org(&env).await.to_string();
    let data = dsnap(&Uuid::new_v4().to_string(), &o, "paid", 1, 0);
    let ev = env.aeiv.event("donation.paid", data.clone());
    env.billing.set_down(true);
    assert_eq!(
        env.webhook(&ev).await.status,
        200,
        "AEIV is answered 2xx once the event is durably stored, whatever billing-svc is doing"
    );
    let st = event_status(&env, ev["id"].as_str().unwrap()).await;
    assert!(st == "received" || st == "failed", "{st}");
    assert_eq!(n_events(&env).await, 1);
    assert!(env.billing.applies().is_empty());
    env.billing.set_down(false);
    env.exec("UPDATE billing_events SET next_retry_at = now() - interval '1 second' WHERE processing_status IN ('failed','received')").await;
    assert_eq!(
        auth_svc::aeiv::process_pending(&env.state, 200)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        event_status(&env, ev["id"].as_str().unwrap()).await,
        "processed"
    );
    assert_eq!(
        env.billing
            .applies()
            .iter()
            .map(|a| a["data"].clone())
            .collect::<Vec<_>>(),
        vec![data]
    );
    assert_eq!(
        auth_svc::aeiv::process_pending(&env.state, 200)
            .await
            .unwrap(),
        0,
        "a processed event is never retried"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn billing_svcs_answer_decides_the_inbox_status_and_an_unknown_answer_is_retried_not_guessed()
{
    for (outcome, expected) in [
        ("applied", "processed"),
        ("unchanged", "processed"),
        ("stale", "stale"),
        ("orphaned", "orphaned"),
        ("mismatch", "conflict"),
        ("invalid", "conflict"),
        ("something-new", "failed"),
    ] {
        let env = Env::new().await;
        let o = org(&env).await.to_string();
        env.billing.set_outcome(Some(json!(outcome)));
        let ev = env.aeiv.event(
            "donation.paid",
            dsnap(&Uuid::new_v4().to_string(), &o, "paid", 1, 0),
        );
        assert_eq!(env.webhook(&ev).await.status, 200);
        assert_eq!(
            event_status(&env, ev["id"].as_str().unwrap()).await,
            expected,
            "{outcome}"
        );
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn only_the_four_contract_event_types_are_applied_and_each_of_them_is_forwarded() {
    let env = Env::new().await;
    let o = org(&env).await.to_string();
    for etype in ["donation.failed", "donation.unknown", "donation."] {
        let ev = env.aeiv.event(
            etype,
            dsnap(&Uuid::new_v4().to_string(), &o, "failed", 1, 0),
        );
        assert_eq!(env.webhook(&ev).await.status, 200);
        assert_eq!(
            event_status(&env, ev["id"].as_str().unwrap()).await,
            "conflict",
            "{etype}"
        );
    }
    assert!(env.billing.applies().is_empty());
    let did = Uuid::new_v4().to_string();
    let chain = [
        ("donation.paid", dsnap(&did, &o, "paid", 1, 0)),
        (
            "donation.partially_refunded",
            dsnap(&did, &o, "partially_refunded", 2, 500),
        ),
        ("donation.disputed", dsnap(&did, &o, "disputed", 3, 500)),
        ("donation.refunded", dsnap(&did, &o, "refunded", 4, 2500)),
    ];
    for (t, d) in &chain {
        assert_eq!(env.webhook(&env.aeiv.event(t, d.clone())).await.status, 200);
    }
    let got: Vec<(String, i64)> = env
        .billing
        .applies()
        .iter()
        .map(|a| {
            (
                a["eventType"].as_str().unwrap().to_owned(),
                a["data"]["version"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        chain
            .iter()
            .map(|(t, d)| ((*t).to_owned(), d["version"].as_i64().unwrap()))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_donation_event_never_touches_subscription_state_or_a_complimentary_grant() {
    let env = Env::new().await;
    let o = env.seed_org("RNR-style", 8, true).await;
    let (g, _) = grant(&env, o, 10).await.unwrap();
    let os = o.to_string();
    let snapshot = |env: &Env| {
        let admin = env.admin.clone();
        async move {
            let s: (String, i32, Option<String>, Option<Uuid>, i32) = sqlx::query_as(
                "SELECT subscription_status, member_limit, aeiv_subscription_id, complimentary_grant_id, last_event_version FROM organization_subscriptions WHERE org_id = $1",
            )
            .bind(o)
            .fetch_one(&admin)
            .await
            .unwrap();
            let gr: (String, i32, String) = sqlx::query_as(
                "SELECT status, seats, plan_type FROM complimentary_grants WHERE org_id = $1",
            )
            .bind(o)
            .fetch_one(&admin)
            .await
            .unwrap();
            let t: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM subscription_transitions WHERE org_id = $1",
            )
            .bind(o)
            .fetch_one(&admin)
            .await
            .unwrap();
            let notes: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM outbox WHERE payload->>'type' = 'billing.notice'",
            )
            .fetch_one(&admin)
            .await
            .unwrap();
            (s, gr, t, notes)
        }
    };
    let before = snapshot(&env).await;
    for ev in [
        env.aeiv.event(
            "donation.paid",
            dsnap(&Uuid::new_v4().to_string(), &os, "paid", 1, 0),
        ),
        env.aeiv.event(
            "donation.disputed",
            dsnap(&Uuid::new_v4().to_string(), &os, "disputed", 1, 0),
        ),
    ] {
        assert_eq!(env.webhook(&ev).await.status, 200);
        assert_eq!(
            event_status(&env, ev["id"].as_str().unwrap()).await,
            "processed"
        );
    }
    let after = snapshot(&env).await;
    assert_eq!(after, before);
    assert_eq!(after.0.3, Some(g.id.parse().unwrap()));
    // interleaved with subscription events for ANOTHER org: neither is affected
    let o2 = org(&env).await;
    let r2 = o2.to_string();
    let activated = env.aeiv.event(
        "subscription.activated",
        env.aeiv.snapshot(
            &r2,
            Snap {
                qty: 12,
                ..Snap::default()
            },
        ),
    );
    let don = env.aeiv.event(
        "donation.paid",
        dsnap(&Uuid::new_v4().to_string(), &r2, "paid", 1, 0),
    );
    let renewed = env.aeiv.event(
        "subscription.renewed",
        env.aeiv.snapshot(
            &r2,
            Snap {
                version: 2,
                qty: 12,
                end: 60 * crate::common::DAY,
                ..Snap::default()
            },
        ),
    );
    for ev in [&activated, &don, &renewed] {
        assert_eq!(env.webhook(ev).await.status, 200);
    }
    let s = sub(&env, o2).await;
    assert_eq!(
        (s.status.as_str(), s.limit, s.last_version),
        ("ACTIVE", 12, 2)
    );
    assert_eq!(
        env.billing.applies().len(),
        3,
        "2 earlier donation events + 1 here"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_donation_event_for_an_organisation_named_by_a_non_uuid_is_still_stored_and_forwarded() {
    let env = Env::new().await;
    let ev = env.aeiv.event(
        "donation.paid",
        dsnap(&Uuid::new_v4().to_string(), "org_123", "paid", 1, 0),
    );
    assert_eq!(env.webhook(&ev).await.status, 200);
    assert_eq!(
        event_status(&env, ev["id"].as_str().unwrap()).await,
        "processed"
    );
    assert_eq!(env.billing.applies().len(), 1);
}

// ── reconciliation by the sync job ───────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn billing_sync_asks_aeiv_about_pending_donations_and_applies_the_snapshot_as_a_pull() {
    let env = Env::new().await;
    let o = org(&env).await.to_string();
    let (paid, unseen, unpaid) = (
        Uuid::new_v4().to_string(),
        Uuid::new_v4().to_string(),
        Uuid::new_v4().to_string(),
    );
    env.billing.set_pending(vec![
        pending(&paid, &o),
        pending(&unseen, &o),
        pending(&unpaid, &o),
    ]);
    env.aeiv.set_donation(&paid, dsnap(&paid, &o, "paid", 1, 0));
    env.aeiv
        .set_donation(&unpaid, dsnap(&unpaid, &o, "pending", 1, 0));
    assert_eq!(billing_sync::run(&env.state).await, 0);
    let applies = env.billing.applies();
    assert_eq!(
        applies.len(),
        1,
        "a donation AEIV has not seen, or that is still unpaid, is left pending and never applied"
    );
    assert_eq!(
        (
            applies[0]["trigger"].as_str(),
            applies[0]["data"]["donation_id"].as_str()
        ),
        (Some("pull"), Some(paid.as_str()))
    );
    assert!(applies[0].get("eventId").is_none() && applies[0].get("eventType").is_none());
    let stats: Value = sqlx::query_scalar("SELECT stats->'donations' FROM billing_sync_runs")
        .fetch_one(&env.admin)
        .await
        .unwrap();
    assert_eq!(
        (
            stats["checked"].as_i64(),
            stats["applied"].as_i64(),
            stats["not_started"].as_i64(),
            stats["still_pending"].as_i64()
        ),
        (Some(3), Some(1), Some(1), Some(1))
    );
    // the pull request is signed over method, path and the empty body, and verified by the fake under the Appendix A rules
    assert_eq!(env.aeiv.bad_signature_seen(), 0);
    assert!(
        env.aeiv
            .pull_calls()
            .iter()
            .any(|c| c.starts_with(&format!("GET {}/donations/{paid}", crate::common::API_PATH)))
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_aeiv_outage_ends_the_donation_pass_without_marking_anything_paid_and_turns_the_run_red()
{
    let env = Env::new().await;
    let o = org(&env).await.to_string();
    let ids: Vec<String> = (0..3).map(|_| Uuid::new_v4().to_string()).collect();
    env.billing
        .set_pending(ids.iter().map(|i| pending(i, &o)).collect());
    env.aeiv.force_donation_error("*", 503);
    assert_eq!(billing_sync::run(&env.state).await, 1);
    assert!(
        env.billing.applies().is_empty(),
        "an unavailable API is never read as a payment result"
    );
    let stats: Value = sqlx::query_scalar("SELECT stats->'donations' FROM billing_sync_runs")
        .fetch_one(&env.admin)
        .await
        .unwrap();
    assert_eq!(stats["stopped"], "aeiv");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn one_bad_donation_does_not_block_the_others_or_the_lifecycle_tick() {
    let env = Env::new().await;
    let o = org(&env).await;
    crate::complimentary::advance(&env, o, 10 * crate::common::DAY).await;
    let os = o.to_string();
    let (good, bad) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    env.billing
        .set_pending(vec![pending(&bad, &os), pending(&good, &os)]);
    env.aeiv
        .set_donation(&good, dsnap(&good, &os, "paid", 1, 0));
    // a donation id AEIV refuses as malformed (400) is that donation's problem only
    env.aeiv.force_donation_error(&bad, 400);
    assert_eq!(
        billing_sync::run(&env.state).await,
        1,
        "the run is red because of the bad one"
    );
    assert_eq!(env.billing.applies().len(), 1);
    assert_eq!(
        sub(&env, o).await.status,
        "SUSPENDED",
        "the subscription tick still ran"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_mismatched_snapshot_is_reported_and_billing_svc_down_does_not_stop_the_subscription_tick()
 {
    let env = Env::new().await;
    let o = org(&env).await;
    let os = o.to_string();
    let did = Uuid::new_v4().to_string();
    env.billing.set_pending(vec![pending(&did, &os)]);
    env.aeiv.set_donation(&did, dsnap(&did, &os, "paid", 1, 0));
    env.billing.set_outcome(Some(json!("mismatch")));
    assert_eq!(
        billing_sync::run(&env.state).await,
        1,
        "unapplied = a person must look"
    );
    let stats: Value = sqlx::query_scalar(
        "SELECT stats->'donations' FROM billing_sync_runs ORDER BY started_at DESC LIMIT 1",
    )
    .fetch_one(&env.admin)
    .await
    .unwrap();
    assert_eq!(stats["unapplied"], 1);
    env.billing.set_outcome(None);
    env.billing.set_down(true);
    crate::complimentary::advance(&env, o, 10 * crate::common::DAY).await;
    assert_eq!(billing_sync::run(&env.state).await, 1);
    assert_eq!(
        sub(&env, o).await.status,
        "SUSPENDED",
        "billing-svc down does not stop the subscription tick"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn without_billing_svc_configured_donations_are_reported_not_failed() {
    let env = Env::with(vec![("BILLING_INTERNAL_BASE", "")]).await;
    assert_eq!(billing_sync::run(&env.state).await, 0);
    let stats: Value = sqlx::query_scalar("SELECT stats FROM billing_sync_runs")
        .fetch_one(&env.admin)
        .await
        .unwrap();
    assert_eq!(stats["donations"], "billing_svc_not_configured");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_missed_donation_event_is_recovered_from_the_shared_feed_and_the_cursor_is_an_event_id() {
    let env = Env::new().await;
    let o = org(&env).await.to_string();
    let did = Uuid::new_v4().to_string();
    let paid = env
        .aeiv
        .event("donation.paid", dsnap(&did, &o, "paid", 1, 0));
    let disputed = env
        .aeiv
        .event("donation.disputed", dsnap(&did, &o, "disputed", 2, 0));
    assert_eq!(feed::pull_events(&env.state).await.unwrap(), 2);
    let got: Vec<(String, String)> = env
        .billing
        .applies()
        .iter()
        .map(|a| {
            (
                a["eventType"].as_str().unwrap().into(),
                a["trigger"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("donation.paid".into(), "event".into()),
            ("donation.disputed".into(), "event".into())
        ]
    );
    let cursor = env
        .scalar_str("SELECT cursor FROM billing_feed_checkpoints ORDER BY id DESC LIMIT 1")
        .await
        .unwrap();
    assert_eq!(cursor, disputed["id"].as_str().unwrap());
    assert!(
        cursor.starts_with("evt_") && !cursor.contains(&did),
        "the cursor is never a synthetic snapshot id"
    );
    let _ = (paid, iso(0));
}
