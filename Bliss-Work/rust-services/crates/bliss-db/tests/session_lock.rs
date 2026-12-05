//! `Db::try_session_advisory_lock` / `SessionLock` against a real Postgres. Requires `--features pg-tests` and the database from
//! `run-db-tests.sh`. This primitive is what serialises a worker's WHOLE drain cycle across replicas (per-key publish order) in
//! bliss-outbox-worker, auth-svc, sticky-svc and integrations-svc, so its safety properties are tested here once, at the source:
//! exclusivity, explicit release, no lock leaked on drop / cancellation / a killed backend, and interlock with the
//! transaction-scoped form that replicas still on the old code use.
#![cfg(feature = "pg-tests")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use bliss_db::Db;
use common::new_db;

async fn db_with(t: &common::TestDb, max: u32) -> Db {
    let mut cfg = t.config();
    cfg.max_connections = max;
    Db::connect(&cfg).await.unwrap()
}

async fn advisory_locks(t: &common::TestDb) -> i64 {
    // Scoped to THIS test's database: tests run in parallel against one server and pg_locks is cluster-wide, so an unscoped count
    // (or terminate, below) would see - and kill - the advisory locks of the other tests.
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND granted \
         AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
    )
        .fetch_one(&t.admin)
        .await
        .unwrap()
}

/// Poll until `f` is true (closing a dropped connection is asynchronous), up to ~5 s.
async fn eventually<F, Fut>(mut f: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..50 {
        if f().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[tokio::test]
async fn exclusive_across_pools_and_replicas_and_released_explicitly() {
    let t = new_db().await;
    let (a, b) = (db_with(&t, 2).await, db_with(&t, 2).await); // two "replicas"
    let held = a.try_session_advisory_lock("drain").await.unwrap().expect("first taker gets it");
    assert!(b.try_session_advisory_lock("drain").await.unwrap().is_none(), "another replica must not get it");
    assert!(a.try_session_advisory_lock("drain").await.unwrap().is_none(), "nor a second session of the same replica");
    // a different key is independent
    let other = b.try_session_advisory_lock("other-service").await.unwrap().expect("different key is free");
    other.release().await;
    held.release().await;
    let again = b.try_session_advisory_lock("drain").await.unwrap().expect("free after explicit release");
    again.release().await;
    assert_eq!(advisory_locks(&t).await, 0, "no advisory lock may remain after release");
}

#[tokio::test]
async fn released_connection_goes_back_to_the_pool_holding_nothing() {
    let t = new_db().await;
    let a = db_with(&t, 1).await; // ONE connection: it is reused for every attempt, so a leaked lock would be visible
    for round in 0..5 {
        let g = a.try_session_advisory_lock("drain").await.unwrap();
        assert!(g.is_some(), "round {round}: the single pooled connection must not still hold the lock");
        g.unwrap().release().await;
        assert_eq!(advisory_locks(&t).await, 0, "round {round}");
    }
}

#[tokio::test]
async fn dropping_the_guard_without_release_cannot_leak_the_lock() {
    // task cancelled / panic path: the guard is dropped while still holding the lock
    let t = new_db().await;
    let (a, b) = (db_with(&t, 1).await, db_with(&t, 1).await);
    drop(a.try_session_advisory_lock("drain").await.unwrap().expect("taker"));
    assert!(
        eventually(|| async { b.try_session_advisory_lock("drain").await.unwrap().map(drop).is_some() }).await,
        "the dropped guard must close its connection so the server releases the lock"
    );
    // and the pool that dropped it still works (a fresh connection replaces the closed one)
    let g = a.try_session_advisory_lock("x").await.unwrap().expect("pool still usable after the close");
    g.release().await;
}

#[tokio::test]
async fn a_killed_backend_releases_the_lock_and_release_does_not_panic() {
    let t = new_db().await;
    let (a, b) = (db_with(&t, 2).await, db_with(&t, 2).await);
    let held = a.try_session_advisory_lock("drain").await.unwrap().expect("taker");
    let killed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT pg_terminate_backend(pid) FROM pg_locks WHERE locktype = 'advisory' AND granted \
         AND database = (SELECT oid FROM pg_database WHERE datname = current_database())) s",
    )
    .fetch_one(&t.admin)
    .await
    .unwrap();
    assert_eq!(killed, 1, "exactly the lock holder's backend was terminated");
    assert!(
        eventually(|| async { b.try_session_advisory_lock("drain").await.unwrap().map(drop).is_some() }).await,
        "the server frees the lock when the holder's connection dies (crashed process / dropped TCP)"
    );
    held.release().await; // unlock on a dead connection: must neither panic nor hand it back to the pool
    let g = a.try_session_advisory_lock("x").await.unwrap().expect("pool recovers from the dead connection");
    g.release().await;
}

#[tokio::test]
async fn interlocks_with_the_transaction_scoped_form() {
    // A replica still running the old drain (pg_try_advisory_xact_lock(hashtext(k)::bigint)) and one running the new session lock
    // must exclude each other, or a rolling deploy could drain concurrently and break per-key order.
    let t = new_db().await;
    let a = db_with(&t, 2).await;
    let held = a.try_session_advisory_lock("drain").await.unwrap().expect("taker");
    let mut tx = sqlx::Acquire::begin(&t.admin).await.unwrap();
    let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtext($1)::bigint)")
        .bind("drain")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert!(!got, "the old transaction-scoped lock must not succeed while the session lock is held");
    tx.rollback().await.unwrap();
    held.release().await;

    // the other way round: an open old-style transaction holds the key, the new lock must refuse
    let mut tx = sqlx::Acquire::begin(&t.admin).await.unwrap();
    let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtext($1)::bigint)")
        .bind("drain")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert!(got);
    assert!(a.try_session_advisory_lock("drain").await.unwrap().is_none(), "session lock must refuse while an old-style xact lock is held");
    tx.commit().await.unwrap();
    let g = a.try_session_advisory_lock("drain").await.unwrap().expect("free once the transaction ends");
    g.release().await;
}

#[tokio::test]
async fn no_transaction_is_open_while_the_lock_is_held() {
    // The point of the session form: the connection holds ONLY the lock — no open transaction, no row locks across a network publish.
    let t = new_db().await;
    let a = db_with(&t, 2).await;
    let held = a.try_session_advisory_lock("drain").await.unwrap().expect("taker");
    let open_xacts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_stat_activity a JOIN pg_locks l ON l.pid = a.pid \
         WHERE l.locktype = 'advisory' AND l.granted AND a.state = 'idle in transaction'",
    )
    .fetch_one(&t.admin)
    .await
    .unwrap();
    assert_eq!(open_xacts, 0, "the lock holder must not be 'idle in transaction'");
    held.release().await;
}
