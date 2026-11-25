#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use bliss_redis::{Redis, RedisConfig};

#[tokio::test]
#[ignore = "requires isolated throwaway Redis; use tests/run-redis-tests.sh"]
async fn real_redis_delivery_outbox_append_and_presence_lookup() {
    let url = std::env::var("BLISS_TEST_WS_REDIS").expect("throwaway Redis DSN");
    assert!(url.contains("ws-test"), "isolated Redis DSN required");
    let redis = Redis::open(RedisConfig::guard(url)).unwrap();
    redis.ping().await.unwrap();

    for index in 0..105 {
        redis
            .append_outbox(
                "outbox:user:u1",
                1_000 + index,
                format!("{{\"eventId\":\"e{index}\"}}").as_bytes(),
                100,
                3600,
            )
            .await
            .unwrap();
    }
    let replay = redis
        .zrangebyscore("outbox:user:u1", f64::NEG_INFINITY, f64::INFINITY)
        .await
        .unwrap();
    assert_eq!(replay.len(), 100, "replay buffer must be hard-capped");

    let members = redis
        .zrangebyscore("presence:u:u1", 0.0, f64::INFINITY)
        .await
        .unwrap();
    assert_eq!(members, ["node-a:conn-a", "node-b:conn-b"]);

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    redis
        .zadd_with_expiry(
            "presence:u:ws-test-presence",
            now,
            "node-test:connection-test",
            now - 120_000,
            600,
        )
        .await
        .unwrap();
    assert_eq!(
        redis
            .zrangebyscore(
                "presence:u:ws-test-presence",
                (now - 120_000) as f64,
                f64::INFINITY,
            )
            .await
            .unwrap(),
        ["node-test:connection-test"]
    );
    redis
        .zrem("presence:u:ws-test-presence", "node-test:connection-test")
        .await
        .unwrap();

    for offset in 0..5 {
        redis
            .append_outbox(
                "outbox:user:ws-test-replay",
                now + offset,
                format!("{{\"eventId\":\"replay-{offset}\"}}").as_bytes(),
                100,
                3600,
            )
            .await
            .unwrap();
    }
    let (events, truncated) = redis
        .replay_outbox("outbox:user:ws-test-replay", now + 2, 100)
        .await
        .unwrap();
    assert!(!truncated);
    assert_eq!(events.len(), 3);
    assert!(String::from_utf8_lossy(&events[0]).contains("replay-2"));
}

/// The pipelined paths routed delivery and `outbox-redrive` actually use (`append_outbox_pipeline`,
/// `zrangebyscore_pipeline`, `get_pipeline`), including the exact per-recipient owed set when one key is
/// the wrong type. Written without a compiler; never executed.
#[tokio::test]
#[ignore = "requires isolated throwaway Redis; use tests/run-redis-tests.sh"]
async fn real_redis_pipelined_outbox_write_reports_exactly_the_failed_recipient() {
    let url = std::env::var("BLISS_TEST_WS_REDIS").expect("throwaway Redis DSN");
    assert!(url.contains("ws-test"), "isolated Redis DSN required");
    let redis = Redis::open(RedisConfig::guard(url)).unwrap();

    // `outbox:user:ws-test-bad` is a STRING, so ZADD against it is refused with WRONGTYPE.
    redis
        .set_with_expiry("outbox:user:ws-test-bad", "x", 600)
        .await
        .unwrap();
    let keys: Vec<String> = ["ws-test-good-1", "ws-test-bad", "ws-test-good-2"]
        .iter()
        .map(|user| format!("outbox:user:{user}"))
        .collect();
    let per_key = redis
        .append_outbox_pipeline(&keys, 1_700_000_000_000, b"\x01compact", 100, 3600)
        .await
        .unwrap();
    assert!(
        per_key[0].is_none() && per_key[2].is_none(),
        "the good recipients landed"
    );
    let refused = per_key[1].as_ref().expect("the wrong-typed key is owed");
    assert!(
        refused.is_rejected(),
        "WRONGTYPE counts as a refusal, which is what parking keys on"
    );

    // Re-writing the same member at the same score is idempotent (one entry, not two).
    redis
        .append_outbox_pipeline(&keys[..1], 1_700_000_000_000, b"\x01compact", 100, 3600)
        .await
        .unwrap();
    assert_eq!(redis.zcard(&keys[0]).await.unwrap(), 1);

    // Trim to the newest 100 on every write.
    for score in 0..105 {
        redis
            .append_outbox_pipeline(
                &keys[..1],
                2_000_000_000_000 + score,
                format!("e{score}").as_bytes(),
                100,
                3600,
            )
            .await
            .unwrap();
    }
    assert_eq!(redis.zcard(&keys[0]).await.unwrap(), 100);

    // Routing lookup: only entries newer than the cutoff, `nodeId:connId` members, one pipeline.
    let presence = vec![
        "presence:u:ws-test-route-1".to_owned(),
        "presence:u:ws-test-route-2".to_owned(),
    ];
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    redis
        .zadd_with_expiry(&presence[0], now, "node-a:c1", now - 120_000, 600)
        .await
        .unwrap();
    redis
        .zadd_with_expiry(&presence[0], now - 500_000, "node-dead:c9", 0, 600)
        .await
        .unwrap();
    let rows = redis
        .zrangebyscore_pipeline(&presence, (now - 120_000) as f64)
        .await
        .unwrap();
    assert_eq!(
        rows[0],
        ["node-a:c1"],
        "an entry past the 120 s stale window is not routable"
    );
    assert!(rows[1].is_empty());

    // Node registry: a pipeline of GETs; a missing registration reads as None.
    redis
        .set_with_expiry("node:ws-test-node-a", "http://10.0.0.1:8080", 30)
        .await
        .unwrap();
    let addrs = redis
        .get_pipeline(&[
            "node:ws-test-node-a".to_owned(),
            "node:ws-test-node-gone".to_owned(),
        ])
        .await
        .unwrap();
    assert_eq!(addrs, [Some("http://10.0.0.1:8080".to_owned()), None]);
}
