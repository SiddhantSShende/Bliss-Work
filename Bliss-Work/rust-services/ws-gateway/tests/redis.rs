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
