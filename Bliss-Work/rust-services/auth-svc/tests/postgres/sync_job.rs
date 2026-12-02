//! The billing sync JOB (`auth-svc billing-sync`) and the lifecycle scheduler end to end against a real Postgres at the RLS-scoped
//! role, driving the real state machine; AEIV is an in-process fake (port of `test_billing_sync_job.py`).
//!
//! Time-driven rules use the shift-the-stored-instants technique of `complimentary::advance` (the Rust service reads the database clock).
//! Not covered here: publishing suspension flags to Redis (no Redis in this suite).

use auth_svc::aeiv;
use auth_svc::billing_sync;
use serde_json::Value;
use sqlx::Connection;
use uuid::Uuid;

use crate::billing::{activate, n_events, org, sub};
use crate::common::{DAY, Env, Snap};
use crate::complimentary::{advance, grant};

async fn status(env: &Env, org: Uuid) -> String {
    sub(env, org).await.status
}

async fn counts(env: &Env, org: Uuid) -> (i64, i64, i64, i64) {
    (
        env.scalar_i64(&format!("SELECT count(*) FROM subscription_transitions WHERE org_id = '{org}'")).await,
        env.scalar_i64(&format!("SELECT count(*) FROM billing_notifications WHERE org_id = '{org}'")).await,
        env.scalar_i64(&format!("SELECT count(*) FROM organization_deletion_jobs WHERE org_id = '{org}'")).await,
        env.scalar_i64(&format!(
            "SELECT count(*) FROM outbox WHERE payload->>'type' = 'billing.notice' AND payload->>'orgId' = '{org}'"
        ))
        .await,
    )
}

async fn tick(env: &Env) -> aeiv::TickResult {
    aeiv::tick(&env.state, 1000).await.unwrap()
}

async fn run_stats(env: &Env) -> (String, Value) {
    let (s, st): (String, Value) = sqlx::query_as(
        "SELECT status, stats FROM billing_sync_runs ORDER BY started_at DESC LIMIT 1",
    )
    .fetch_one(&env.admin)
    .await
    .unwrap();
    (s, st)
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_active_subscription_stays_active_and_nothing_is_written() {
    let env = Env::new().await;
    let o = org(&env).await;
    activate(
        &env,
        o,
        Snap {
            plan: "annual",
            qty: 10,
            start: -100 * DAY,
            end: 265 * DAY,
            ..Snap::default()
        },
    )
    .await;
    let before = sub(&env, o).await;
    let res = tick(&env).await;
    assert_eq!(status(&env, o).await, "ACTIVE");
    assert!(res.transitions.is_empty(), "{:?}", res.transitions);
    assert_eq!(sub(&env, o).await.limit, before.limit);
    // the only transition on record is the activation itself
    assert_eq!(counts(&env, o).await.0, 1);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn trial_expiry_grace_suspension_and_deletion_scheduling_follow_the_policy() {
    let env = Env::new().await;
    let o = org(&env).await;
    advance(&env, o, 7 * DAY + 60).await; // the trial ended a minute ago
    assert_eq!(tick(&env).await.counts()["expirations"], 1);
    assert_eq!(status(&env, o).await, "TRIAL_EXPIRED");
    advance(&env, o, DAY + 23 * 3600).await; // 1 day 23 h after expiry: inside the 48 h recovery window
    tick(&env).await;
    assert_eq!(status(&env, o).await, "TRIAL_EXPIRED");
    advance(&env, o, 2 * 3600).await; // recovery over
    let res = tick(&env).await;
    assert_eq!(status(&env, o).await, "SUSPENDED");
    assert_eq!(res.counts()["suspensions"], 1);
    let ok = env
        .scalar_i64(&format!(
            "SELECT count(*) FROM organization_deletion_jobs j JOIN organization_subscriptions s ON s.org_id = j.org_id \
             WHERE j.org_id = '{o}' AND j.status = 'scheduled' AND j.scheduled_at = s.trial_ends_at + interval '7 days'"
        ))
        .await;
    assert_eq!(ok, 1, "deletion is scheduled 7 days after the trial's end");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_renewal_restores_the_organization_and_cancels_the_scheduled_deletion() {
    let env = Env::new().await;
    let o = org(&env).await;
    advance(&env, o, 10 * DAY).await;
    tick(&env).await;
    assert_eq!(status(&env, o).await, "SUSPENDED");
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
    assert_eq!((s.status.as_str(), s.limit), ("ACTIVE", 12));
    let jobs: Vec<String> =
        sqlx::query_scalar("SELECT status FROM organization_deletion_jobs WHERE org_id = $1")
            .bind(o)
            .fetch_all(&env.admin)
            .await
            .unwrap();
    assert_eq!(jobs, vec!["cancelled"]);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_run_that_was_missed_is_fully_recovered_by_the_next_one() {
    let env = Env::new().await;
    let o = org(&env).await;
    advance(&env, o, 3 * DAY).await;
    tick(&env).await; // last tick before the outage
    advance(&env, o, 11 * DAY).await; // nothing ran for 11 days
    let res = tick(&env).await;
    assert_eq!(
        status(&env, o).await,
        "DELETION_PENDING",
        "straight to where the clock says it is"
    );
    assert_eq!(res.transitions.len(), 1);
    assert_eq!(
        (
            res.transitions[0].old.as_str(),
            res.transitions[0].new.as_str()
        ),
        ("TRIAL_ACTIVE", "DELETION_PENDING")
    );
    assert!(tick(&env).await.transitions.is_empty());
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_job_schedules_deletion_but_never_deletes_anything() {
    let env = Env::new().await;
    let o = org(&env).await;
    let (uid, _) = env.seed_role_user(o, "org_admin").await;
    advance(&env, o, 200 * DAY).await; // far past every grace period
    tick(&env).await;
    assert_eq!(status(&env, o).await, "DELETION_PENDING");
    assert_eq!(
        env.scalar_str(&format!(
            "SELECT status FROM organization_deletion_jobs WHERE org_id = '{o}'"
        ))
        .await
        .as_deref(),
        Some("scheduled")
    );
    assert!(
        env.scalar_str(&format!(
            "SELECT deleted_at::text FROM orgs WHERE id = '{o}'"
        ))
        .await
        .is_none()
    );
    assert_eq!(
        env.scalar_i64(&format!("SELECT count(*) FROM users WHERE id = '{uid}'"))
            .await,
        1
    );
}

// ── complimentary grants ─────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_complimentary_grant_beats_an_expired_trial_and_pays_nothing() {
    let env = Env::new().await;
    let o = env.seed_org("Grantee", 0, true).await;
    grant(&env, o, 10).await.unwrap();
    // the stored row is deliberately stale: only the grant keeps it alive
    env.exec(&format!("UPDATE organization_subscriptions SET subscription_status = 'TRIAL_EXPIRED' WHERE org_id = '{o}'")).await;
    advance(&env, o, 40 * DAY).await;
    let res = tick(&env).await;
    assert_eq!(status(&env, o).await, "ACTIVE");
    assert_eq!(res.complimentary_protected, 1, "healed from the grant");
    let s = sub(&env, o).await;
    assert_eq!(
        (
            s.limit,
            s.plan.as_deref(),
            s.aeiv_sub.clone(),
            s.last_payment.clone()
        ),
        (10, Some("annual"), None, None)
    );
    let mut shifted = 40;
    for d in [90, 200, 364] {
        advance(&env, o, (d - shifted) * DAY).await;
        shifted = d;
        tick(&env).await;
        assert_eq!(status(&env, o).await, "ACTIVE", "day {d}");
    }
    assert!(env.aeiv.pull_calls().is_empty(), "AEIV never asked");
    assert_eq!(n_events(&env).await, 0);
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM billing_handover_tokens")
            .await,
        0
    );
    assert_eq!(sub(&env, o).await.limit, 10, "seats never touched");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_complimentary_grant_expires_on_time_then_the_normal_policy_applies() {
    let env = Env::new().await;
    let o = env.seed_org("Grantee", 0, true).await;
    grant(&env, o, 10).await.unwrap();
    assert_eq!(status(&env, o).await, "ACTIVE");
    advance(&env, o, 365 * DAY - 60).await; // one minute before the end
    tick(&env).await;
    assert_eq!(status(&env, o).await, "ACTIVE");
    advance(&env, o, 60).await; // exactly the end
    tick(&env).await;
    assert_eq!(status(&env, o).await, "CANCELLED", "ended: 48 h recovery");
    advance(&env, o, 49 * 3600).await;
    let res = tick(&env).await;
    assert_eq!(status(&env, o).await, "SUSPENDED");
    assert_eq!(res.counts()["suspensions"], 1);
    assert!(
        env.aeiv.pull_calls().is_empty(),
        "no AEIV 'did it renew?' check"
    );
    let ok = env
        .scalar_i64(&format!(
            "SELECT count(*) FROM organization_deletion_jobs j JOIN complimentary_grants g ON g.org_id = j.org_id \
             WHERE j.org_id = '{o}' AND j.scheduled_at = g.expires_at + interval '7 days'"
        ))
        .await;
    assert_eq!(ok, 1);
    assert_eq!(
        env.scalar_str(&format!(
            "SELECT status FROM complimentary_grants WHERE org_id = '{o}'"
        ))
        .await
        .as_deref(),
        Some("active"),
        "history kept"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_live_grant_survives_aeiv_being_unreachable() {
    let env = Env::new().await;
    let o = env.seed_org("Grantee", 0, true).await;
    grant(&env, o, 10).await.unwrap();
    env.aeiv.set_down(true);
    advance(&env, o, 30 * DAY).await;
    let res = tick(&env).await;
    assert_eq!(status(&env, o).await, "ACTIVE");
    assert_eq!((res.errors, res.complimentary_protected), (0, 1));
}

// ── idempotency, locking, failure handling ───────────────────────────────────

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn repeating_a_run_changes_and_duplicates_nothing() {
    let env = Env::new().await;
    let o = org(&env).await;
    env.seed_role_user(o, "org_admin").await; // someone to notify
    advance(&env, o, 10 * DAY).await;
    let comp = env.seed_org("Grantee", 0, true).await;
    grant(&env, comp, 10).await.unwrap();
    assert_eq!(billing_sync::run(&env.state).await, 0);
    let first = (counts(&env, o).await, counts(&env, comp).await);
    assert_eq!(status(&env, o).await, "SUSPENDED");
    assert_eq!(
        (first.0.2, first.0.0),
        (1, 1),
        "one deletion job, one transition"
    );
    assert!(first.0.1 >= 1, "a notification ledger row");
    let s1 = (sub(&env, o).await.limit, sub(&env, comp).await.limit);
    for _ in 0..3 {
        assert_eq!(billing_sync::run(&env.state).await, 0);
    }
    assert_eq!(
        (counts(&env, o).await, counts(&env, comp).await),
        first,
        "no duplicate audit / notices / deletion rows"
    );
    assert_eq!(s1, (sub(&env, o).await.limit, sub(&env, comp).await.limit));
    let runs: Vec<String> =
        sqlx::query_scalar("SELECT status FROM billing_sync_runs ORDER BY started_at")
            .fetch_all(&env.admin)
            .await
            .unwrap();
    assert_eq!(runs, vec!["ok"; 4]);
    let first_stats: Value =
        sqlx::query_scalar("SELECT stats FROM billing_sync_runs ORDER BY started_at LIMIT 1")
            .fetch_one(&env.admin)
            .await
            .unwrap();
    assert_eq!(first_stats["suspensions"], 1);
    assert_eq!(first_stats["complimentary_protected"], 1);
    assert_eq!(first_stats["aeiv"], "ok");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_second_concurrent_run_is_refused_by_the_database_lock() {
    let env = Env::new().await;
    // another run holds the advisory lock (a dedicated session, exactly how the job holds it)
    let opts: sqlx::postgres::PgConnectOptions =
        env.state.settings.auth_database_url.parse().unwrap();
    let mut holder = sqlx::postgres::PgConnection::connect_with(&opts)
        .await
        .unwrap();
    let got: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_lock(hashtext('blisswork:billing_sync')::bigint)",
    )
    .fetch_one(&mut holder)
    .await
    .unwrap();
    assert!(got);
    assert_eq!(billing_sync::run(&env.state).await, 0, "skipped, exit 0");
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM billing_sync_runs")
            .await,
        0,
        "a skipped run leaves no ledger row"
    );
    // racing runs when the lock is free: every one exits 0 and every ledger row is 'ok'
    sqlx::query("SELECT pg_advisory_unlock_all()")
        .execute(&mut holder)
        .await
        .unwrap();
    holder.close().await.unwrap();
    let (a, b, c, d) = tokio::join!(
        billing_sync::run(&env.state),
        billing_sync::run(&env.state),
        billing_sync::run(&env.state),
        billing_sync::run(&env.state)
    );
    assert_eq!((a, b, c, d), (0, 0, 0, 0));
    let rows: Vec<String> = sqlx::query_scalar("SELECT status FROM billing_sync_runs")
        .fetch_all(&env.admin)
        .await
        .unwrap();
    assert!(
        !rows.is_empty() && rows.iter().all(|s| s == "ok"),
        "{rows:?}"
    );
    assert_eq!(
        billing_sync::run(&env.state).await,
        0,
        "the lock is free again afterwards"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_database_failure_rolls_the_whole_organization_back_and_the_rest_continue() {
    let env = Env::new().await;
    let bad = org(&env).await;
    let good = org(&env).await;
    for o in [bad, good] {
        advance(&env, o, 10 * DAY).await;
    }
    // a failure AFTER the status was written, inside the org's own transaction
    env.exec(&format!(
        "CREATE FUNCTION itest_boom() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
           IF NEW.org_id = '{bad}' THEN RAISE EXCEPTION 'simulated failure after the status was written'; END IF; RETURN NEW; END $$; \
         CREATE TRIGGER itest_boom BEFORE INSERT ON subscription_transitions FOR EACH ROW EXECUTE FUNCTION itest_boom()"
    ))
    .await;
    let res = tick(&env).await;
    assert_eq!(res.errors, 1);
    assert_eq!(
        status(&env, bad).await,
        "TRIAL_ACTIVE",
        "status, transition, deletion job: all undone"
    );
    assert_eq!(counts(&env, bad).await, (0, 0, 0, 0));
    assert_eq!(
        status(&env, good).await,
        "SUSPENDED",
        "one bad org does not stop the rest"
    );
    env.exec("DROP TRIGGER itest_boom ON subscription_transitions; DROP FUNCTION itest_boom()")
        .await;
    assert_eq!(tick(&env).await.errors, 0);
    assert_eq!(
        status(&env, bad).await,
        "SUSPENDED",
        "the next run recovers it"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_failing_run_is_recorded_and_exits_nonzero() {
    let env = Env::new().await;
    org(&env).await;
    env.exec("REVOKE SELECT ON organization_subscriptions FROM auth_user")
        .await; // even the owner can lose a privilege
    assert_eq!(billing_sync::run(&env.state).await, 1);
    let (st, err): (String, Option<String>) =
        sqlx::query_as("SELECT status, error FROM billing_sync_runs")
            .fetch_one(&env.admin)
            .await
            .unwrap();
    assert_eq!(st, "failed");
    assert!(err.is_some(), "the failure is recorded on the run");
    assert_eq!(
        billing_sync::check(&env.state.db, 45).await.unwrap(),
        1,
        "a failed run is not healthy"
    );
    env.exec("GRANT SELECT ON organization_subscriptions TO auth_user")
        .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn without_aeiv_credentials_the_job_is_green_and_still_processes_expiries() {
    let env = Env::with(vec![("AEIV_API_SECRETS", "")]).await;
    let o = org(&env).await;
    advance(&env, o, 10 * DAY).await;
    assert_eq!(billing_sync::run(&env.state).await, 0);
    assert_eq!(
        status(&env, o).await,
        "SUSPENDED",
        "not held back: AEIV cannot know this org"
    );
    let (st, stats) = run_stats(&env).await;
    assert_eq!(
        (st.as_str(), stats["aeiv"].as_str()),
        ("ok", Some("not_configured"))
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_unreachable_configured_aeiv_degrades_the_run_but_the_tick_still_runs() {
    let env = Env::new().await;
    let o = org(&env).await;
    advance(&env, o, 10 * DAY).await;
    env.aeiv.set_down(true);
    assert_eq!(billing_sync::run(&env.state).await, 1, "unit goes red");
    let (st, stats) = run_stats(&env).await;
    assert_eq!(
        (st.as_str(), stats["aeiv"].as_str()),
        ("degraded", Some("unreachable"))
    );
    // the tick ran; with AEIV configured but down the suspension is held back (the Python test asserts TRIAL_EXPIRED)
    assert_eq!(status(&env, o).await, "TRIAL_EXPIRED");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_crashed_run_is_marked_abandoned_by_the_next_one() {
    let env = Env::new().await;
    env.exec("INSERT INTO billing_sync_runs (id, started_at) VALUES (gen_random_uuid(), now() - interval '2 hours')").await;
    assert_eq!(billing_sync::run(&env.state).await, 0);
    let mut s: Vec<String> = sqlx::query_scalar("SELECT status FROM billing_sync_runs")
        .fetch_all(&env.admin)
        .await
        .unwrap();
    s.sort();
    assert_eq!(s, vec!["abandoned", "ok"]);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_health_check_reports_the_last_completed_run() {
    let env = Env::new().await;
    assert_eq!(
        billing_sync::check(&env.state.db, 45).await.unwrap(),
        1,
        "never ran"
    );
    assert_eq!(billing_sync::run(&env.state).await, 0);
    assert_eq!(billing_sync::check(&env.state.db, 45).await.unwrap(), 0);
    env.exec("UPDATE billing_sync_runs SET finished_at = now() - interval '2 hours'")
        .await;
    assert_eq!(
        billing_sync::check(&env.state.db, 45).await.unwrap(),
        1,
        "stale: the timer stopped"
    );
    assert_eq!(billing_sync::check(&env.state.db, 180).await.unwrap(), 0);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_run_pulls_missed_events_and_snapshots_for_orgs_that_should_have_renewed() {
    let env = Env::new().await;
    let o = org(&env).await;
    // AEIV renewed it; the webhook was lost. The org looks RENEWAL_DUE locally.
    activate(
        &env,
        o,
        Snap {
            start: -25 * DAY,
            end: 5 * DAY,
            ..Snap::default()
        },
    )
    .await;
    env.aeiv.event(
        "subscription.renewed",
        env.aeiv.snapshot(
            &o.to_string(),
            Snap {
                version: 2,
                start: 5 * DAY,
                end: 35 * DAY,
                ..Snap::default()
            },
        ),
    );
    assert_eq!(billing_sync::run(&env.state).await, 0);
    assert_eq!(status(&env, o).await, "ACTIVE");
    assert_eq!(sub(&env, o).await.last_version, 2);
    let (_, stats) = run_stats(&env).await;
    assert_eq!(stats["pulled"], 1);
}
