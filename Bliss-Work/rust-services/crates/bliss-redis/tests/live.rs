//! `bliss-redis` against a REAL Redis (a throwaway container; see `run-redis-tests.sh`).
//! `#[ignore]`d by default: they need `BLISS_TEST_REDIS*` to point at it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::{Duration, Instant};

use bliss_redis::{Redis, RedisConfig};

fn var(n: &str) -> String {
    std::env::var(n).unwrap_or_else(|_| panic!("{n} must be set (see tests/run-redis-tests.sh)"))
}

fn guard(url: String) -> Redis {
    Redis::open(RedisConfig::guard(url)).unwrap()
}

async fn raw() -> redis::aio::MultiplexedConnection {
    redis::Client::open(var("BLISS_TEST_REDIS"))
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "needs the throwaway redis"]
async fn mget_returns_values_in_key_order_with_none_for_missing() {
    let mut c = raw().await;
    let _: () = redis::cmd("SET")
        .arg("t:mget:a")
        .arg("1")
        .query_async(&mut c)
        .await
        .unwrap();
    let _: () = redis::cmd("SET")
        .arg("t:mget:empty")
        .arg("")
        .query_async(&mut c)
        .await
        .unwrap();
    let _: () = redis::cmd("SET")
        .arg("t:mget:uni")
        .arg("h\u{e9}llo \u{65e5}\u{672c} \u{1F600}")
        .query_async(&mut c)
        .await
        .unwrap();
    let r = guard(var("BLISS_TEST_REDIS"));
    let got = r
        .mget(&["t:mget:a", "t:mget:missing", "t:mget:empty", "t:mget:uni"])
        .await
        .unwrap();
    assert_eq!(
        got,
        [
            Some("1".to_owned()),
            None,
            Some(String::new()),
            Some("h\u{e9}llo \u{65e5}\u{672c} \u{1F600}".to_owned())
        ]
    );
    assert_eq!(r.mget(&[]).await.unwrap(), Vec::<Option<String>>::new());
    assert_eq!(r.get("t:mget:a").await.unwrap().as_deref(), Some("1"));
    assert_eq!(r.get("t:mget:missing").await.unwrap(), None);
    r.ping().await.unwrap();
}

#[tokio::test]
#[ignore = "needs the throwaway redis"]
async fn scan_match_finds_exactly_the_matching_keys_across_many_cursor_pages() {
    let mut c = raw().await;
    for i in 0..1500 {
        let _: () = redis::cmd("SET")
            .arg(format!("t:scan:orgsusp:{i:04}"))
            .arg("1")
            .query_async(&mut c)
            .await
            .unwrap();
    }
    for i in 0..300 {
        let _: () = redis::cmd("SET")
            .arg(format!("t:scan:other:{i}"))
            .arg("1")
            .query_async(&mut c)
            .await
            .unwrap();
    }
    let r = guard(var("BLISS_TEST_REDIS"));
    let keys = r.scan_match("t:scan:orgsusp:*", 100).await.unwrap();
    assert_eq!(keys.len(), 1500);
    assert!(keys.iter().all(|k| k.starts_with("t:scan:orgsusp:")));
    assert!(
        r.scan_match("t:scan:nothing:*", 100)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
#[ignore = "needs the throwaway redis"]
async fn opening_never_connects_and_a_refused_connection_fails_fast() {
    let started = Instant::now();
    let r = guard(var("BLISS_TEST_REDIS_DOWN"));
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "open must not touch the network"
    );
    let t = Instant::now();
    let err = r.get("k").await.unwrap_err();
    assert!(
        t.elapsed() < Duration::from_millis(600),
        "took {:?}",
        t.elapsed()
    );
    assert!(
        !err.to_string().contains("redis://"),
        "the URL must not leak into the error: {err}"
    );
}

#[tokio::test]
#[ignore = "needs the throwaway redis and its frozen twin"]
async fn a_frozen_server_is_cut_off_at_the_response_limit() {
    // The twin is `docker pause`d: the kernel still accepts the connection, nothing ever answers.
    let r = guard(var("BLISS_TEST_REDIS_FROZEN"));
    let t = Instant::now();
    let err = r.mget(&["a", "b", "c"]).await.unwrap_err();
    let took = t.elapsed();
    assert!(
        took >= Duration::from_millis(200) && took < Duration::from_millis(900),
        "took {took:?} ({err})"
    );
}

#[tokio::test]
#[ignore = "needs the throwaway redis"]
async fn the_connection_is_re_established_after_the_server_drops_it() {
    let r = guard(var("BLISS_TEST_REDIS"));
    r.ping().await.unwrap();
    let mut c = raw().await;
    // Kill every normal client but this one: the cached connection is now dead.
    let _: u64 = redis::cmd("CLIENT")
        .arg("KILL")
        .arg("TYPE")
        .arg("normal")
        .arg("SKIPME")
        .arg("yes")
        .query_async(&mut c)
        .await
        .unwrap();
    let first = r.ping().await; // may fail once on the dead socket...
    let second = r.ping().await; // ...but must come back by itself, no restart of the client
    assert!(second.is_ok(), "first={first:?} second={second:?}");
}

#[tokio::test]
#[ignore = "needs the throwaway redis"]
async fn a_malformed_url_is_rejected_at_open_without_echoing_it() {
    let err = Redis::open(RedisConfig::guard("not a url with a s3cret-password"))
        .err()
        .unwrap();
    assert!(!err.to_string().contains("s3cret"), "{err}");
}
