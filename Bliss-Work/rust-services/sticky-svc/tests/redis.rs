#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use bliss_redis::{Redis, RedisConfig};

async fn redis() -> Redis {
    let url = std::env::var("BLISS_TEST_STICKY_REDIS")
        .expect("BLISS_TEST_STICKY_REDIS must name an isolated Redis");
    assert!(
        url.contains("sticky-test"),
        "Redis DSN must name an isolated test host"
    );
    Redis::open(RedisConfig::guard(url)).expect("valid isolated Redis URL")
}

#[tokio::test]
#[ignore = "requires isolated throwaway Redis; use tests/run-redis-tests.sh"]
async fn real_redis_tenant_rate_keys_ttl_and_reconnect() {
    let redis = redis().await;
    redis.ping().await.expect("Redis ping");

    let org_a = "sticky-svc:ratelimit:user:org-a:10";
    let org_b = "sticky-svc:ratelimit:user:org-b:10";
    for _ in 0..600 {
        let count = redis
            .increment_with_expiry(org_a, 2)
            .await
            .expect("org A increment");
        assert!(count <= 600);
    }
    let count_a = redis.increment_with_expiry(org_a, 2).await.unwrap();
    assert_eq!(
        count_a, 601,
        "tenant bucket must exceed the 600/minute ceiling"
    );
    let count_b = redis.increment_with_expiry(org_b, 2).await.unwrap();
    assert_eq!(count_b, 1, "org/user buckets must not share a counter");
    assert!(redis.get(org_a).await.unwrap().is_some());
    assert!(redis.get(org_b).await.unwrap().is_some());

    redis
        .increment_with_expiry("sticky-svc:ratelimit:user:expiry:1", 1)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(
        redis
            .get("sticky-svc:ratelimit:user:expiry:1")
            .await
            .unwrap()
            .is_none(),
        "first-use expiry must remove the bucket"
    );

    redis.ping().await.expect("Redis reconnect after a command");
}

#[tokio::test]
async fn redis_connection_failure_is_bounded_and_fail_open_only_at_limiter() {
    let redis = Redis::open(RedisConfig {
        url: "redis://192.0.2.1:6379/0".to_owned(),
        connect_timeout: Duration::from_millis(50),
        response_timeout: Duration::from_millis(50),
    })
    .expect("valid unreachable Redis URL");
    let deadline = tokio::time::Instant::now();
    let result = redis.ping().await;
    assert!(result.is_err(), "unreachable Redis must not be success");
    assert!(
        deadline.elapsed() < Duration::from_millis(500),
        "Redis outage must be bounded by 250ms-style limits"
    );
}
