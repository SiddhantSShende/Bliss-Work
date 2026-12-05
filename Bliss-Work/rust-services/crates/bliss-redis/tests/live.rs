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

#[tokio::test]
#[ignore = "benchmark - needs the throwaway redis"]
async fn benchmark_redis_ops_latency() {
    let r = guard(var("BLISS_TEST_REDIS"));
    let mut c = raw().await;
    
    // Clear any existing test keys
    let _: () = redis::cmd("FLUSHDB").query_async(&mut c).await.unwrap();
    
    // Benchmark SET operations
    let iterations = 10000;
    let payload = "x".repeat(100);
    
    let start = Instant::now();
    for i in 0..iterations {
        let _: () = redis::cmd("SET")
            .arg(format!("bench:set:{i}"))
            .arg(&payload)
            .query_async(&mut c)
            .await
            .unwrap();
    }
    let set_elapsed = start.elapsed();
    let set_ops = iterations as f64 / set_elapsed.as_secs_f64();
    
    // Benchmark GET operations
    let start = Instant::now();
    for i in 0..iterations {
        let _: Option<String> = redis::cmd("GET")
            .arg(format!("bench:set:{i}"))
            .query_async(&mut c)
            .await
            .unwrap();
    }
    let get_elapsed = start.elapsed();
    let get_ops = iterations as f64 / get_elapsed.as_secs_f64();
    
    // Benchmark MGET operations (batch of 100)
    let batch_size = 100;
    let batches = iterations / batch_size;
    let start = Instant::now();
    for b in 0..batches {
        let keys: Vec<String> = (0..batch_size).map(|i| format!("bench:set:{}", b * batch_size + i)).collect();
        let key_refs: Vec<&str> = keys.iter().map(|s| s.as_str()).collect();
        let _: Vec<Option<String>> = r.mget(&key_refs).await.unwrap();
    }
    let mget_elapsed = start.elapsed();
    let mget_ops = iterations as f64 / mget_elapsed.as_secs_f64();
    
    // Benchmark pipeline operations
    let start = Instant::now();
    let mut pipe = redis::pipe();
    for i in 0..iterations {
        pipe.cmd("SET").arg(format!("bench:pipe:{i}")).arg(&payload);
    }
    let _: () = pipe.query_async(&mut c).await.unwrap();
    let pipe_elapsed = start.elapsed();
    let pipe_ops = iterations as f64 / pipe_elapsed.as_secs_f64();
    
    // Get Redis memory info
    let info: String = redis::cmd("INFO").arg("memory").query_async(&mut c).await.unwrap();
    let used_memory = info.lines()
        .find(|l| l.starts_with("used_memory_human:"))
        .map(|l| l.split(':').nth(1).unwrap_or("unknown").trim())
        .unwrap_or("unknown");
    
    let peak_memory = info.lines()
        .find(|l| l.starts_with("used_memory_peak_human:"))
        .map(|l| l.split(':').nth(1).unwrap_or("unknown").trim())
        .unwrap_or("unknown");
    
    // Get key count
    let key_count: u64 = redis::cmd("DBSIZE").query_async(&mut c).await.unwrap();
    
    let set_result = format!("BENCHMARK: Redis SET ops: {:.0} ops/s ({:.2} ms per 10k)", set_ops, set_elapsed.as_secs_f64() * 1000.0);
    let get_result = format!("BENCHMARK: Redis GET ops: {:.0} ops/s ({:.2} ms per 10k)", get_ops, get_elapsed.as_secs_f64() * 1000.0);
    let mget_result = format!("BENCHMARK: Redis MGET ops: {:.0} ops/s ({:.2} ms per 10k)", mget_ops, mget_elapsed.as_secs_f64() * 1000.0);
    let pipe_result = format!("BENCHMARK: Redis Pipeline ops: {:.0} ops/s ({:.2} ms per 10k)", pipe_ops, pipe_elapsed.as_secs_f64() * 1000.0);
    let mem_result = format!("BENCHMARK: Redis Memory: used={}, peak={}, keys={}", used_memory, peak_memory, key_count);
    eprintln!("{}", set_result);
    eprintln!("{}", get_result);
    eprintln!("{}", mget_result);
    eprintln!("{}", pipe_result);
    eprintln!("{}", mem_result);
    std::fs::write("/work/tmp/redis_benchmark_set.txt", &set_result).ok();
    std::fs::write("/work/tmp/redis_benchmark_get.txt", &get_result).ok();
    std::fs::write("/work/tmp/redis_benchmark_mget.txt", &mget_result).ok();
    std::fs::write("/work/tmp/redis_benchmark_pipe.txt", &pipe_result).ok();
    std::fs::write("/work/tmp/redis_benchmark_mem.txt", &mem_result).ok();
    
    // Assert reasonable performance (these are loose bounds)
    assert!(set_ops > 1000.0, "SET throughput too low: {:.0} ops/s", set_ops);
    assert!(get_ops > 1000.0, "GET throughput too low: {:.0} ops/s", get_ops);
    assert!(mget_ops > 5000.0, "MGET throughput too low: {:.0} ops/s", mget_ops);
    assert!(pipe_ops > 10000.0, "Pipeline throughput too low: {:.0} ops/s", pipe_ops);
}

#[tokio::test]
#[ignore = "benchmark - needs the throwaway redis"]
async fn benchmark_redis_zset_operations() {
    let _r = guard(var("BLISS_TEST_REDIS"));
    let mut c = raw().await;
    
    // Clear any existing test keys
    let _: () = redis::cmd("FLUSHDB").query_async(&mut c).await.unwrap();
    
    let iterations = 5000;
    let user_id = "bench_user";
    let key = format!("outbox:user:{}", user_id);
    
    // Benchmark ZADD (simulating AppendOutbox)
    let start = Instant::now();
    for i in 0..iterations {
        let score = 1_000_000_000_000 + i as u64;
        let member = format!("{{\"eventId\":\"e{}\"}}", i);
        let _: () = redis::cmd("ZADD")
            .arg(&key)
            .arg(score)
            .arg(&member)
            .query_async(&mut c)
            .await
            .unwrap();
        // Trim to max 100 (simulating AppendOutbox trim)
        let _: () = redis::cmd("ZREMRANGEBYRANK")
            .arg(&key)
            .arg(0)
            .arg(-101)
            .query_async(&mut c)
            .await
            .unwrap();
    }
    let zadd_elapsed = start.elapsed();
    let zadd_ops = iterations as f64 / zadd_elapsed.as_secs_f64();
    
    // Benchmark ZRANGEBYSCORE (simulating Replay)
    let start = Instant::now();
    for _ in 0..100 {
        let _: Vec<String> = redis::cmd("ZRANGEBYSCORE")
            .arg(&key)
            .arg("-inf")
            .arg("+inf")
            .query_async(&mut c)
            .await
            .unwrap();
    }
    let zrange_elapsed = start.elapsed();
    let zrange_ops = 100.0 / zrange_elapsed.as_secs_f64();
    
    // Get memory info
    let info: String = redis::cmd("INFO").arg("memory").query_async(&mut c).await.unwrap();
    let used_memory = info.lines()
        .find(|l| l.starts_with("used_memory_human:"))
        .map(|l| l.split(':').nth(1).unwrap_or("unknown").trim())
        .unwrap_or("unknown");
    
    let key_count: u64 = redis::cmd("DBSIZE").query_async(&mut c).await.unwrap();
    
    let zadd_result = format!("BENCHMARK: Redis ZADD+TRIM ops: {:.0} ops/s ({:.2} ms per 5k)", zadd_ops, zadd_elapsed.as_secs_f64() * 1000.0);
    let zrange_result = format!("BENCHMARK: Redis ZRANGEBYSCORE ops: {:.0} ops/s ({:.2} ms per 100)", zrange_ops, zrange_elapsed.as_secs_f64() * 1000.0);
    let zset_mem_result = format!("BENCHMARK: Redis ZSET Memory: used={}, keys={}", used_memory, key_count);
    eprintln!("{}", zadd_result);
    eprintln!("{}", zrange_result);
    eprintln!("{}", zset_mem_result);
    std::fs::write("/work/tmp/redis_benchmark_zadd.txt", &zadd_result).ok();
    std::fs::write("/work/tmp/redis_benchmark_zrange.txt", &zrange_result).ok();
    std::fs::write("/work/tmp/redis_benchmark_zset_mem.txt", &zset_mem_result).ok();
    
    assert!(zadd_ops > 500.0, "ZADD+TRIM throughput too low: {:.0} ops/s", zadd_ops);
    assert!(zrange_ops > 1000.0, "ZRANGEBYSCORE throughput too low: {:.0} ops/s", zrange_ops);
}
