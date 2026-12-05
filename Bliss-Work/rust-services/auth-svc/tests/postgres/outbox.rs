//! The transactional outbox against a real Postgres: claiming with `FOR UPDATE SKIP LOCKED` across two replicas, the single-drainer advisory
//! lock, publish failures, oversize quarantine and secret redaction. Only the Kafka producer (an external system) is a stand-in
//! (ports of `test_outbox_single_drainer.py`, `test_outbox_oversize_quarantine.py`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use auth_svc::events::{BATCH_LIMIT, DRAIN_LOCK_KEY, DrainError, Poller, Sink};
use bliss_db::system::SystemPurpose;
use bliss_outbox::OutboxTx;
use serde_json::{Value, json};
use sqlx::Connection;
use uuid::Uuid;

use crate::common::Env;

const KEY: &str = "one-key";

#[derive(Default)]
struct Rec {
    sent: Mutex<Vec<(String, String, Value)>>,
    fail_first: Mutex<bool>,
    fail_always: Mutex<bool>,
}

/// Records the global send order. Each send yields to the runtime, which is what lets an unserialised second drain interleave.
#[derive(Clone)]
struct Shared(Arc<Rec>);

impl Sink for Shared {
    async fn send(&self, topic: &str, key: &[u8], value: &[u8]) -> Result<(), String> {
        tokio::time::sleep(Duration::from_millis(2)).await;
        {
            let mut ff = self.0.fail_first.lock().unwrap();
            if *ff {
                *ff = false;
                return Err("broker refused this message".into());
            }
        }
        if *self.0.fail_always.lock().unwrap() {
            return Err("broker down".into());
        }
        let v: Value = serde_json::from_slice(value).unwrap_or(Value::Null);
        self.0.sent.lock().unwrap().push((
            topic.to_owned(),
            String::from_utf8_lossy(key).into_owned(),
            v,
        ));
        Ok(())
    }
}

impl Rec {
    fn ns(&self) -> Vec<i64> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .map(|(_, _, v)| v["n"].as_i64().unwrap())
            .collect()
    }
}

async fn seed(env: &Env, count: i64) {
    env.exec("DELETE FROM outbox").await;
    for n in 0..count {
        sqlx::query(
            "INSERT INTO outbox (id, topic, kafka_key, payload, created_at) VALUES ($1, 'auth.events', $2, $3, now() + make_interval(secs => $4))",
        )
        .bind(Uuid::new_v4())
        .bind(KEY)
        .bind(json!({"n": n}))
        .bind(n as f64)
        .execute(&env.admin)
        .await
        .unwrap();
    }
}

fn poller(env: &Env, rec: &Arc<Rec>) -> Poller<Shared> {
    Poller::new(env.state.db.clone(), Shared(rec.clone()))
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn concurrent_drains_publish_one_batch_in_order_and_the_skipped_replica_loses_nothing() {
    let env = Env::new().await;
    let total = 150;
    seed(&env, total).await; // more than the batch limit, so a second drain has something left to claim
    let rec = Arc::new(Rec::default());
    let (a, b) = (poller(&env, &rec), poller(&env, &rec));
    let (ra, rb) = tokio::join!(a.drain_once(), b.drain_once());
    let (ra, rb) = (ra.unwrap(), rb.unwrap());
    assert_eq!(
        rec.ns(),
        (0..BATCH_LIMIT).collect::<Vec<_>>(),
        "exactly one replica may drain per cycle, and its batch must be in order (a={ra}, b={rb})"
    );
    assert_eq!(ra.max(rb) as i64, BATCH_LIMIT);
    assert_eq!(ra.min(rb), 0);
    // the skipped replica loses nothing: the next cycle takes the rest, after it
    b.drain_once().await.unwrap();
    assert_eq!(rec.ns(), (0..total).collect::<Vec<_>>());
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM outbox WHERE published_at IS NULL")
            .await,
        0
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_drain_skips_while_another_session_holds_the_lock() {
    let env = Env::new().await;
    seed(&env, 3).await;
    let rec = Arc::new(Rec::default());
    let p = poller(&env, &rec);
    let mut holder = env
        .db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    assert!(
        OutboxTx::try_advisory_lock(holder.conn(), DRAIN_LOCK_KEY)
            .await
            .unwrap()
    );
    assert_eq!(p.drain_once().await.unwrap(), 0);
    assert!(rec.ns().is_empty());
    holder.rollback().await.unwrap(); // transaction end releases the lock
    assert_eq!(p.drain_once().await.unwrap(), 3);
    assert_eq!(rec.ns(), vec![0, 1, 2]);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_lock_is_released_after_a_failed_publish_and_the_attempt_is_recorded() {
    let env = Env::new().await;
    seed(&env, 3).await;
    let rec = Arc::new(Rec::default());
    *rec.fail_first.lock().unwrap() = true;
    let (a, b) = (poller(&env, &rec), poller(&env, &rec));
    match a.drain_once().await {
        Err(DrainError::Broker(m)) => assert!(m.contains("refused"), "{m}"),
        other => panic!("expected a broker error, got {other:?}"),
    }
    assert_eq!(
        env.scalar_i64("SELECT publish_attempts::bigint FROM outbox ORDER BY created_at LIMIT 1")
            .await,
        1,
        "the attempt counter is committed even though the row stays unpublished"
    );
    // another replica can drain straight away, and starts at the oldest row
    b.drain_once().await.unwrap();
    assert_eq!(rec.ns(), vec![0, 1, 2]);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_poison_row_is_dead_lettered_after_the_attempt_limit_and_stops_blocking() {
    let env = Env::new().await;
    seed(&env, 2).await;
    // one attempt short of the limit
    env.exec(&format!(
        "UPDATE outbox SET publish_attempts = {} WHERE (payload->>'n')::int = 0",
        auth_svc::events::MAX_PUBLISH_ATTEMPTS - 1
    ))
    .await;
    let rec = Arc::new(Rec::default());
    *rec.fail_first.lock().unwrap() = true;
    assert!(poller(&env, &rec).drain_once().await.is_err());
    assert_eq!(
        env.scalar_i64("SELECT count(*) FROM outbox WHERE dead_lettered_at IS NOT NULL")
            .await,
        1
    );
    assert_eq!(
        poller(&env, &rec).drain_once().await.unwrap(),
        1,
        "the healthy row behind it is published"
    );
    assert_eq!(rec.ns(), vec![1]);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn skip_locked_hands_two_replicas_disjoint_batches() {
    let env = Env::new().await;
    seed(&env, 10).await;
    let mut t1 = env
        .db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let mut t2 = env
        .db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let a = OutboxTx::claim(t1.conn(), 6).await.unwrap();
    let b = OutboxTx::claim(t2.conn(), 6).await.unwrap(); // does NOT block on a's row locks
    assert_eq!(a.len(), 6);
    assert_eq!(
        b.len(),
        4,
        "the second replica gets only the rows the first did not lock"
    );
    let ids_a: std::collections::HashSet<&String> = a.iter().map(|r| &r.id).collect();
    assert!(
        b.iter().all(|r| !ids_a.contains(&r.id)),
        "no row is claimed twice"
    );
    t1.rollback().await.unwrap();
    // released: a third claim sees the rows t1 had locked (t2 still holds its 4)
    let mut t3 = env
        .db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .unwrap();
    let c = OutboxTx::claim(t3.conn(), 10).await.unwrap();
    assert_eq!(c.len(), 6);
    t3.rollback().await.unwrap();
    t2.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_row_locked_by_another_session_is_skipped_not_waited_on_and_published_later() {
    let env = Env::new().await;
    seed(&env, 3).await;
    let opts: sqlx::postgres::PgConnectOptions =
        env.state.settings.auth_database_url.parse().unwrap();
    let mut other = sqlx::postgres::PgConnection::connect_with(&opts)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut other).await.unwrap();
    sqlx::query("SELECT set_config('app.bypass_rls', 'on', true)")
        .execute(&mut other)
        .await
        .unwrap();
    sqlx::query("SELECT id FROM outbox WHERE (payload->>'n')::int = 0 FOR UPDATE")
        .execute(&mut other)
        .await
        .unwrap();
    let rec = Arc::new(Rec::default());
    let p = poller(&env, &rec);
    let n = tokio::time::timeout(Duration::from_secs(10), p.drain_once())
        .await
        .expect("must not block on a locked row")
        .unwrap();
    assert_eq!((n, rec.ns()), (2, vec![1, 2]));
    sqlx::query("ROLLBACK").execute(&mut other).await.unwrap();
    assert_eq!(p.drain_once().await.unwrap(), 1);
    assert_eq!(rec.ns(), vec![1, 2, 0]);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_oversize_payload_is_quarantined_not_retried_and_the_rest_are_published() {
    let env = Env::new().await;
    seed(&env, 2).await;
    let big = "x".repeat(auth_svc::events::MAX_PUBLISH_BYTES + 10);
    sqlx::query("INSERT INTO outbox (id, topic, kafka_key, payload, created_at) VALUES ($1, 'auth.events', 'big', $2, now() - interval '1 hour')")
        .bind(Uuid::new_v4())
        .bind(json!({"n": 99, "blob": big}))
        .execute(&env.admin)
        .await
        .unwrap();
    let rec = Arc::new(Rec::default());
    assert_eq!(poller(&env, &rec).drain_once().await.unwrap(), 2);
    assert_eq!(rec.ns(), vec![0, 1]);
    let (dead, err): (bool, Option<String>) = sqlx::query_as(
        "SELECT dead_lettered_at IS NOT NULL, publish_error FROM outbox WHERE kafka_key = 'big'",
    )
    .fetch_one(&env.admin)
    .await
    .unwrap();
    assert!(dead && err.unwrap_or_default().contains("exceeds"));
    assert_eq!(
        poller(&env, &rec).drain_once().await.unwrap(),
        0,
        "never retried"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn secret_bearing_events_are_stripped_before_publishing_but_stay_in_the_outbox() {
    let env = Env::new().await;
    env.exec("DELETE FROM outbox").await;
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, 'auth.events', 'k', $2)")
        .bind(id)
        .bind(json!({"type": "invite.created", "orgId": "o1", "inviteUrl": "https://x/secret", "recipientEmail": "a@b.c", "n": 1}))
        .execute(&env.admin)
        .await
        .unwrap();
    let rec = Arc::new(Rec::default());
    assert_eq!(poller(&env, &rec).drain_once().await.unwrap(), 1);
    let sent = rec.sent.lock().unwrap().clone();
    let v = &sent[0].2;
    assert!(
        v.get("inviteUrl").is_none() && v.get("recipientEmail").is_none(),
        "{v}"
    );
    assert_eq!(v["outboxId"], id.to_string());
    assert_eq!(v["orgId"], "o1");
    // the secret is still retrievable by the internal, token-protected endpoint until redaction
    let r = env
        .internal_get(
            &format!("/internal/outbox-events/{id}"),
            Some(crate::common::INTERNAL_TOKEN),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["inviteUrl"], "https://x/secret");
    assert_eq!(
        r.headers.get("cache-control").and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn domain_events_written_by_real_requests_are_drained_in_per_user_order() {
    let env = Env::new().await;
    let acct = env.signup("Org A", "a@a.example.com").await;
    let r = env
        .send(
            "PATCH",
            "/auth/me",
            Some(&acct.access),
            Some(json!({"displayName": "Renamed"})),
            &[],
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let rec = Arc::new(Rec::default());
    let n = poller(&env, &rec).drain_once().await.unwrap();
    assert!(n >= 1);
    let sent = rec.sent.lock().unwrap().clone();
    // signup also places the org in the routing directory: that event goes to its own topic
    let topics: std::collections::BTreeSet<&str> = sent.iter().map(|(t, ..)| t.as_str()).collect();
    assert_eq!(
        topics,
        ["auth.events", auth_svc::routing::TOPIC_ROUTING]
            .into_iter()
            .collect()
    );
    let auth: Vec<_> = sent.iter().filter(|(t, ..)| t == "auth.events").collect();
    assert_eq!(auth[0].2["type"], "user.created");
    assert_eq!(auth[0].1, acct.user_id, "keyed by userId");
    assert_eq!(
        env.scalar_i64(
            "SELECT count(*) FROM outbox WHERE published_at IS NULL AND dead_lettered_at IS NULL"
        )
        .await,
        0
    );
}

// ── whole-cycle drain lock (B-AUTH-16): session-level, no open transaction across the publish ─────────────────────────────────────────

/// A sink whose publish takes long enough to inspect the database while it is in flight.
#[derive(Clone)]
struct Slow(Arc<Rec>, Duration);

impl Sink for Slow {
    async fn send(&self, topic: &str, key: &[u8], value: &[u8]) -> Result<(), String> {
        tokio::time::sleep(self.1).await;
        Shared(self.0.clone()).send(topic, key, value).await
    }
}

const ADVISORY_HELD: &str = "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND granted \
     AND database = (SELECT oid FROM pg_database WHERE datname = current_database())";

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_drain_lock_is_held_for_the_whole_publish_without_an_open_transaction_and_released_after() {
    let env = Env::new().await;
    seed(&env, 1).await;
    let rec = Arc::new(Rec::default());
    let p = Poller::new(env.state.db.clone(), Slow(rec.clone(), Duration::from_millis(600)));
    let task = tokio::spawn(async move { p.drain_once().await });
    tokio::time::sleep(Duration::from_millis(250)).await; // mid-publish
    assert_eq!(env.scalar_i64(ADVISORY_HELD).await, 1, "the drain lock is held while Kafka is being written");
    assert_eq!(
        env.scalar_i64(
            "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND state LIKE 'idle in transaction%' \
             AND pid <> pg_backend_pid()"
        )
        .await,
        0,
        "no transaction may be open across the publish"
    );
    assert_eq!(task.await.unwrap().unwrap(), 1);
    assert_eq!(env.scalar_i64(ADVISORY_HELD).await, 0, "released when the cycle ends");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_replica_arriving_mid_publish_skips_and_the_first_replicas_rows_stay_in_order() {
    let env = Env::new().await;
    seed(&env, 6).await;
    let rec = Arc::new(Rec::default());
    let a = Poller::new(env.state.db.clone(), Slow(rec.clone(), Duration::from_millis(80)));
    let b = Poller::new(env.state.db.clone(), Slow(rec.clone(), Duration::from_millis(80)));
    let ta = tokio::spawn(async move { a.drain_once().await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(b.drain_once().await.unwrap(), 0, "B must not drain while A holds the cycle");
    assert_eq!(ta.await.unwrap().unwrap(), 6);
    assert_eq!(rec.ns(), vec![0, 1, 2, 3, 4, 5], "one key, strictly in order");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_lock_holder_whose_connection_is_killed_releases_the_lock_to_another_replica() {
    let env = Env::new().await;
    let held = env.state.db.try_session_advisory_lock(DRAIN_LOCK_KEY).await.unwrap().expect("first taker");
    assert!(env.state.db.try_session_advisory_lock(DRAIN_LOCK_KEY).await.unwrap().is_none(), "exclusive while held");
    env.exec(
        "SELECT pg_terminate_backend(pid) FROM pg_locks WHERE locktype = 'advisory' AND granted \
         AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
    )
    .await; // the owner crashes
    tokio::time::sleep(Duration::from_millis(300)).await;
    let next = env.state.db.try_session_advisory_lock(DRAIN_LOCK_KEY).await.unwrap();
    assert!(next.is_some(), "the server dropped the dead owner's lock");
    held.release().await; // unlock on a dead connection must not panic or leak
    next.unwrap().release().await;
    assert_eq!(env.scalar_i64(ADVISORY_HELD).await, 0);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn dropping_the_guard_without_release_closes_the_connection_instead_of_leaking_the_lock() {
    let env = Env::new().await;
    drop(env.state.db.try_session_advisory_lock(DRAIN_LOCK_KEY).await.unwrap().expect("taker")); // task cancelled / panic path
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(env.scalar_i64(ADVISORY_HELD).await, 0, "a dropped guard must never return a lock-holding connection to the pool");
    assert!(env.state.db.try_session_advisory_lock(DRAIN_LOCK_KEY).await.unwrap().is_some());
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_failed_first_event_is_retried_first_and_the_second_replica_continues_in_order() {
    let env = Env::new().await;
    seed(&env, 4).await;
    let rec = Arc::new(Rec::default());
    *rec.fail_first.lock().unwrap() = true;
    let (a, b) = (poller(&env, &rec), poller(&env, &rec));
    assert!(a.drain_once().await.is_err());
    assert_eq!(b.drain_once().await.unwrap(), 4);
    assert_eq!(rec.ns(), vec![0, 1, 2, 3], "nothing behind the failed row was published ahead of it");
}
