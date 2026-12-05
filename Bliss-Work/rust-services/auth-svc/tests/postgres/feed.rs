//! The AEIV events feed: checkpoints, refused cursors, malformed answers, late-committed events and webhook/pull interplay, against a real
//! Postgres and the in-process AEIV (port of the core of `test_aeiv_feed_recovery.py`, `test_aeiv_feed_replay.py`,
//! `test_aeiv_feed_donation_events.py`, whose donation behaviour was removed; the events below are the recorded-and-ignored kind). Not ported: page-budget exhaustion, the replay-pass resume/crash tests and checkpoint pruning
//! (see the report's uncovered list).

use auth_svc::billing_sync;
use auth_svc::feed::{self, FeedError};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::billing::{event_status, org, sub};
use crate::common::{Env, Snap};

fn dsnap(did: &str, org: &str, status: &str, version: i64) -> Value {
    json!({"donation_id": did, "aeiv_order_id": "ord_01J8Z3TESTVEC7R0000000000Q", "status": status, "amount_minor": 2500, "currency": "USD",
           "amount_refunded_minor": 0, "payment_reference": "pay_TESTVECTOR0002", "paid_at": "2027-01-15T08:00:05.000Z",
           "organization_ref": org, "user_ref": "user_9", "version": version})
}

/// A feed event of a kind BlissWork does not support (`donation.*`): AEIV still sends it, the inbox records it as `stale` and applies nothing.
/// It is the vehicle for the feed-mechanics tests because it needs no subscription state. Returns the issued envelope.
fn paid(env: &Env, org: &str) -> Value {
    env.aeiv.event(
        "donation.paid",
        dsnap(&Uuid::new_v4().to_string(), org, "paid", 1),
    )
}

async fn checkpoints(env: &Env) -> Vec<String> {
    sqlx::query_scalar("SELECT cursor FROM billing_feed_checkpoints ORDER BY id")
        .fetch_all(&env.admin)
        .await
        .unwrap()
}

/// The ids of the stored events the inbox has recorded as `stale` (ignored, never applied).
async fn recorded(env: &Env) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT event_id FROM billing_events WHERE processing_status = 'stale' ORDER BY event_id",
    )
    .fetch_all(&env.admin)
    .await
    .unwrap()
}

async fn run_ok(env: &Env) -> Value {
    assert_eq!(billing_sync::run(&env.state).await, 0);
    sqlx::query_scalar("SELECT stats FROM billing_sync_runs ORDER BY started_at DESC LIMIT 1")
        .fetch_one(&env.admin)
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_cursor_aeiv_refuses_is_recovered_by_reading_the_feed_again_from_the_start() {
    for code in ["invalid_cursor", "unknown_cursor"] {
        let env = Env::new().await;
        let o = org(&env).await.to_string();
        env.aeiv.set_cursor_code(code);
        let (e1, e2) = (paid(&env, &o), paid(&env, &o));
        env.exec(
            "INSERT INTO billing_feed_checkpoints (cursor) VALUES ('evt_AEIV_never_heard_of_this')",
        )
        .await;
        let stats = run_ok(&env).await; // NOT degraded
        assert_eq!(stats["aeiv"], "ok", "{code}");
        assert_eq!(stats["feed"]["cursor_resets"], 1, "{code}");
        for e in [&e1, &e2] {
            assert_eq!(
                event_status(&env, e["id"].as_str().unwrap()).await,
                "stale",
                "{code}"
            );
        }
        assert_eq!(
            checkpoints(&env).await,
            vec![e2["id"].as_str().unwrap().to_owned()],
            "the refused cursor is gone; the checkpoint is a real AEIV id"
        );
        let before = env.aeiv.feed_afters().len();
        let stats = run_ok(&env).await;
        assert_eq!(stats["feed"]["cursor_resets"], 0);
        assert_eq!(
            env.aeiv.feed_afters()[before],
            e2["id"].as_str().map(str::to_owned),
            "resumes from the recorded checkpoint"
        );
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn after_cursor_recovery_subscription_events_missed_by_webhook_are_still_applied() {
    let env = Env::new().await;
    let o = org(&env).await;
    let r = o.to_string();
    env.aeiv.set_cursor_code("invalid_cursor");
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
    );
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
    env.exec("INSERT INTO billing_feed_checkpoints (cursor) VALUES ('snap_sub_A_1')")
        .await; // the OLD defect's synthetic cursor
    run_ok(&env).await;
    let s = sub(&env, o).await;
    assert_eq!((s.limit, s.status.as_str()), (15, "ACTIVE"));
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_refused_cursor_never_loops_it_restarts_once_and_then_the_error_surfaces() {
    let env = Env::new().await;
    let o = org(&env).await.to_string();
    paid(&env, &o);
    env.aeiv.force_feed(400, json!({"error": "invalid_cursor"}));
    env.exec("INSERT INTO billing_feed_checkpoints (cursor) VALUES ('evt_x')")
        .await;
    match feed::pull_feed(&env.state).await {
        Err(FeedError::Aeiv(e)) => assert_eq!((e.status, e.code.as_str()), (400, "invalid_cursor")),
        other => panic!(
            "expected the AEIV error to surface, got {:?}",
            other.map(|_| ())
        ),
    }
    assert_eq!(
        env.aeiv.feed_afters(),
        vec![Some("evt_x".to_owned()), None],
        "one restart from the beginning, then the error surfaces"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_400_that_is_not_about_the_cursor_is_an_error_and_the_checkpoint_survives() {
    let env = Env::new().await;
    let o = org(&env).await.to_string();
    let ev = paid(&env, &o);
    feed::pull_feed(&env.state).await.unwrap();
    let cp = checkpoints(&env).await;
    env.aeiv.force_feed(400, json!({"error": "invalid_limit"}));
    match feed::pull_feed(&env.state).await {
        Err(FeedError::Aeiv(e)) => assert_eq!(e.code, "invalid_limit"),
        other => panic!("expected an error, got {:?}", other.map(|_| ())),
    }
    assert_eq!(
        env.aeiv.feed_afters().last().cloned().flatten(),
        ev["id"].as_str().map(str::to_owned),
        "the cursor was not discarded and no restart was attempted"
    );
    assert_eq!(checkpoints(&env).await, cp);
    // the SAME code without a cursor is not recoverable either
    env.aeiv.force_feed(400, json!({"error": "invalid_cursor"}));
    env.exec("DELETE FROM billing_feed_checkpoints").await;
    assert!(feed::pull_feed(&env.state).await.is_err());
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_malformed_feed_answer_is_an_error_never_read_as_no_events() {
    let answers: [(&str, u16, &str); 5] = [
        ("not-json", 200, "<html>maintenance</html>"),
        ("not-an-object", 200, "[\"a list\"]"),
        ("events-not-a-list", 200, "{\"events\": \"nope\"}"),
        ("events-missing", 200, "{\"has_more\": false}"),
        (
            "no-usable-event",
            200,
            "{\"events\": [{\"type\": \"no id\"}, \"junk\", 7]}",
        ),
    ];
    for (name, status, raw) in answers {
        let env = Env::new().await;
        let o = org(&env).await.to_string();
        paid(&env, &o);
        feed::pull_feed(&env.state).await.unwrap();
        let cp = checkpoints(&env).await;
        paid(&env, &o);
        env.aeiv.force_feed_raw(status, raw);
        assert_eq!(
            billing_sync::run(&env.state).await,
            1,
            "{name}: degraded, AEIV could not be read"
        );
        let (st, stats): (String, Value) = sqlx::query_as(
            "SELECT status, stats FROM billing_sync_runs ORDER BY started_at DESC LIMIT 1",
        )
        .fetch_one(&env.admin)
        .await
        .unwrap();
        assert_eq!(
            (st.as_str(), stats["aeiv"].as_str()),
            ("degraded", Some("unreachable")),
            "{name}"
        );
        assert_eq!(
            checkpoints(&env).await,
            cp,
            "{name}: the checkpoint is where it was"
        );
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_missed_middle_event_is_recovered_and_the_delivered_ones_are_not_applied_twice() {
    let env = Env::new().await;
    let o = org(&env).await.to_string();
    let (e1, e2, e3) = (paid(&env, &o), paid(&env, &o), paid(&env, &o));
    assert_eq!(env.webhook(&e1).await.status, 200);
    assert_eq!(env.webhook(&e3).await.status, 200); // e2's delivery was lost
    assert_eq!(recorded(&env).await.len(), 2);
    assert_eq!(
        checkpoints(&env).await,
        Vec::<String>::new(),
        "webhook delivery never moves the pull checkpoint"
    );
    let n = feed::pull_events(&env.state).await.unwrap();
    assert!(n >= 1, "{n}");
    let got = recorded(&env).await;
    let mut want: Vec<String> = [&e1, &e2, &e3]
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_owned())
        .collect();
    want.sort();
    assert_eq!(got, want, "every event is recorded exactly once");
    assert_eq!(
        checkpoints(&env).await.last(),
        e3["id"].as_str().map(str::to_owned).as_ref()
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_event_committed_after_a_higher_one_was_served_is_found_by_the_replay() {
    let env = Env::new().await;
    let o = org(&env).await.to_string();
    let (e1, e2, e3) = (paid(&env, &o), paid(&env, &o), paid(&env, &o));
    env.aeiv.hide(e2["id"].as_str().unwrap()); // issued but not yet committed on AEIV's side
    let stats = run_ok(&env).await;
    assert_eq!(stats["pulled"], 2);
    assert_eq!(
        event_status(&env, e2["id"].as_str().unwrap()).await,
        "<none>"
    );
    env.aeiv.commit(e2["id"].as_str().unwrap()); // it carries a LOWER id than the head the forward read already passed
    let stats = run_ok(&env).await;
    assert!(stats["feed"]["late"].as_i64().unwrap() >= 1, "{stats}");
    assert_eq!(
        event_status(&env, e2["id"].as_str().unwrap()).await,
        "stale"
    );
    let got = recorded(&env).await;
    let mut want: Vec<String> = [&e1, &e2, &e3]
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_owned())
        .collect();
    want.sort();
    assert_eq!(got, want, "each event recorded once");
    // and a later run neither re-applies it nor reports it again
    let stats = run_ok(&env).await;
    assert_eq!(stats["feed"]["late"], 0);
    assert_eq!(recorded(&env).await.len(), 3);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn donation_events_from_the_feed_are_recorded_as_stale_and_never_applied_or_sent_anywhere() {
    let env = Env::new().await;
    let o = org(&env).await.to_string();
    let did = Uuid::new_v4().to_string();
    let paid_ev = env.aeiv.event("donation.paid", dsnap(&did, &o, "paid", 1));
    let disputed = env
        .aeiv
        .event("donation.disputed", dsnap(&did, &o, "disputed", 2));
    run_ok(&env).await;
    for ev in [&paid_ev, &disputed] {
        assert_eq!(
            event_status(&env, ev["id"].as_str().unwrap()).await,
            "stale"
        );
    }
    let note = env
        .scalar_str("SELECT error FROM billing_events WHERE event_type = 'donation.paid'")
        .await
        .unwrap_or_default();
    assert!(note.contains("does not support donations"), "{note}");
    // a duplicate of the dispute (delivered later by webhook) is harmless; the subscription state is untouched
    assert_eq!(env.webhook(&disputed).await.status, 200);
    assert_eq!(recorded(&env).await.len(), 2);
}
