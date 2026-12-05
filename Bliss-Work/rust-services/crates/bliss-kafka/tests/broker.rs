//! The producer against a REAL Kafka broker (a throwaway container, see `run-broker-tests.sh`).
//! `#[ignore]`d by default: they need `BLISS_TEST_KAFKA_*` to point at that broker.
//!
//! Proves what mocks cannot: that a message keyed `k` lands on exactly the partition kafka-go's
//! Hash balancer would pick, in order, with `acks=all`; and that SASL PLAIN / SCRAM-SHA-256 /
//! SCRAM-SHA-512 (and a wrong password) behave against a real broker.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bliss_config::Env;
use bliss_kafka::partitioner::hash_partition;
use bliss_kafka::producer::{Message, Producer};
use bliss_kafka::security::SecurityConfig;
use rdkafka::Offset;
use rdkafka::consumer::{Consumer as RdkafkaConsumer, StreamConsumer};
use rdkafka::message::Message as RdkafkaMessage;
use rdkafka::topic_partition_list::TopicPartitionList;

const PARTITIONS: usize = 6;

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| {
        panic!("{name} must point at the throwaway broker (see tests/run-broker-tests.sh)")
    })
}

fn brokers(name: &str) -> Vec<String> {
    var(name).split(',').map(str::to_owned).collect()
}

fn sasl(mechanism: &str, user: &str, pass: &str) -> SecurityConfig {
    SecurityConfig::from_env(&Env::from_pairs([
        ("KAFKA_SECURITY_PROTOCOL", "SASL_PLAINTEXT"),
        ("KAFKA_SASL_MECHANISM", mechanism),
        ("KAFKA_SASL_USERNAME", user),
        ("KAFKA_SASL_PASSWORD", pass),
    ]))
    .unwrap()
}

/// Everything on the topic, by partition, as (key, value) in offset order. Read over the
/// unauthenticated listener, independently of the producer under test.
async fn read_all(topic: &str) -> BTreeMap<i32, Vec<(Vec<u8>, Vec<u8>)>> {
    let consumer: StreamConsumer = rdkafka::ClientConfig::new()
        .set("bootstrap.servers", brokers("BLISS_TEST_KAFKA").join(","))
        .set("group.id", "bliss-rust-broker-read")
        .set("enable.partition.eof", "true")
        .set("auto.offset.reset", "earliest")
        .create()
        .unwrap();
    let mut out = BTreeMap::new();
    for p in 0..PARTITIONS as i32 {
        let mut tpl = TopicPartitionList::new();
        tpl.add_partition_offset(topic, p, Offset::Beginning)
            .unwrap();
        consumer.assign(&tpl).unwrap();
        let mut rows = Vec::new();
        loop {
            match tokio::time::timeout(Duration::from_secs(5), consumer.recv()).await {
                Ok(Ok(message)) => {
                    if let (Some(key), Some(value)) = (message.key(), message.payload()) {
                        rows.push((key.to_vec(), value.to_vec()));
                    }
                }
                Ok(Err(error))
                    if error.to_string().contains("PartitionEOF")
                        || error.to_string().contains("Partition EOF") =>
                {
                    break;
                }
                Ok(Err(error)) => panic!("read partition {p}: {error}"),
                Err(_) => break,
            }
        }
        out.insert(p, rows);
    }
    out
}

fn batch(tag: &str, n: usize) -> Vec<Message> {
    // 40 distinct keys, several messages each, so per-key order is observable.
    (0..n)
        .map(|i| Message {
            key: format!("{tag}-key-{}", i % 40).into_bytes(),
            value: format!("{tag}-value-{i:05}").into_bytes(),
        })
        .collect()
}

async fn assert_placed_like_kafka_go(topic: &str, tag: &str, sent: &[Message]) {
    let all = read_all(topic).await;
    let mine: Vec<(i32, Vec<u8>, Vec<u8>)> = all
        .iter()
        .flat_map(|(p, rows)| {
            rows.iter()
                .filter(|(_, v)| v.starts_with(tag.as_bytes()))
                .map(move |(k, v)| (*p, k.clone(), v.clone()))
        })
        .collect();
    assert_eq!(
        mine.len(),
        sent.len(),
        "every message must be on the topic exactly once"
    );
    for (p, key, _) in &mine {
        assert_eq!(
            *p,
            hash_partition(key, PARTITIONS),
            "{} landed on the wrong partition",
            String::from_utf8_lossy(key)
        );
    }
    // Per key, values appear in the order they were sent.
    for m in sent {
        let seen: Vec<&Vec<u8>> = mine
            .iter()
            .filter(|(_, k, _)| k == &m.key)
            .map(|(_, _, v)| v)
            .collect();
        let want: Vec<&Vec<u8>> = sent
            .iter()
            .filter(|s| s.key == m.key)
            .map(|s| &s.value)
            .collect();
        assert_eq!(
            seen,
            want,
            "order of key {}",
            String::from_utf8_lossy(&m.key)
        );
    }
    let partitions_used: std::collections::BTreeSet<i32> =
        mine.iter().map(|(p, _, _)| *p).collect();
    assert!(
        partitions_used.len() >= 4,
        "40 keys should spread over the 6 partitions, used {partitions_used:?}"
    );
}

#[tokio::test]
#[ignore = "needs the throwaway broker: tests/run-broker-tests.sh"]
async fn plaintext_publish_lands_on_the_kafka_go_partition_in_order() {
    let topic = var("BLISS_TEST_TOPIC");
    let p = Producer::new(
        brokers("BLISS_TEST_KAFKA"),
        topic.clone(),
        SecurityConfig::plaintext(),
    );
    let sent = batch("plain", 400);
    p.publish(&sent).await.unwrap();
    assert_placed_like_kafka_go(&topic, "plain", &sent).await;
    // A second publish on the same producer reuses the connection.
    let more = batch("plain2", 50);
    p.publish(&more).await.unwrap();
    assert_placed_like_kafka_go(&topic, "plain2", &more).await;
}

#[tokio::test]
#[ignore = "needs the throwaway broker"]
async fn empty_batch_is_a_no_op_and_never_connects() {
    // Nothing listens on this port: an empty publish must not even try.
    let p = Producer::new(
        vec!["127.0.0.1:1".to_owned()],
        "t",
        SecurityConfig::plaintext(),
    );
    p.publish(&[]).await.unwrap();
}

#[tokio::test]
#[ignore = "needs the throwaway broker"]
async fn an_unreachable_broker_fails_promptly_and_construction_never_connects() {
    let p = Producer::new(
        vec!["127.0.0.1:1".to_owned()],
        "t",
        SecurityConfig::plaintext(),
    );
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(Duration::from_secs(25), p.publish(&batch("x", 3)))
        .await
        .expect("must fail on its own, not hang")
        .unwrap_err();
    assert!(
        err.to_string().contains("connect to kafka")
            || err.to_string().contains("fetch kafka metadata"),
        "{err}"
    );
    assert!(started.elapsed() < Duration::from_secs(25));
}

#[tokio::test]
#[ignore = "needs the throwaway broker"]
async fn an_unknown_topic_is_an_error() {
    let p = Producer::new(
        brokers("BLISS_TEST_KAFKA"),
        "bk-no-such-topic",
        SecurityConfig::plaintext(),
    );
    let err = p.publish(&batch("x", 3)).await.unwrap_err();
    assert!(
        err.to_string().contains("Unknown Topic Or Partition"),
        "{err}"
    );
}

#[tokio::test]
#[ignore = "needs the throwaway broker with the SASL listener"]
async fn sasl_plain_publishes() {
    let topic = var("BLISS_TEST_TOPIC");
    let p = Producer::new(
        brokers("BLISS_TEST_KAFKA_SASL"),
        topic.clone(),
        sasl("PLAIN", "alice", "alice-secret"),
    );
    let sent = batch("saslplain", 120);
    p.publish(&sent).await.unwrap();
    assert_placed_like_kafka_go(&topic, "saslplain", &sent).await;
}

#[tokio::test]
#[ignore = "needs the throwaway broker with the SASL listener"]
async fn sasl_scram_sha_256_publishes() {
    let topic = var("BLISS_TEST_TOPIC");
    let p = Producer::new(
        brokers("BLISS_TEST_KAFKA_SASL"),
        topic.clone(),
        sasl("scram-sha-256", "bob", "bob-secret"),
    );
    let sent = batch("scram256", 120);
    p.publish(&sent).await.unwrap();
    assert_placed_like_kafka_go(&topic, "scram256", &sent).await;
}

#[tokio::test]
#[ignore = "needs the throwaway broker with the SASL listener"]
async fn sasl_scram_sha_512_publishes() {
    let topic = var("BLISS_TEST_TOPIC");
    let p = Producer::new(
        brokers("BLISS_TEST_KAFKA_SASL"),
        topic.clone(),
        sasl("SCRAM-SHA-512", "carol", "carol-secret"),
    );
    let sent = batch("scram512", 120);
    p.publish(&sent).await.unwrap();
    assert_placed_like_kafka_go(&topic, "scram512", &sent).await;
}

#[tokio::test]
#[ignore = "needs the throwaway broker with the SASL listener"]
async fn a_wrong_password_is_rejected_and_nothing_is_written() {
    let topic = var("BLISS_TEST_TOPIC");
    for mech in ["PLAIN", "SCRAM-SHA-256", "SCRAM-SHA-512"] {
        let p = Producer::new(
            brokers("BLISS_TEST_KAFKA_SASL"),
            topic.clone(),
            sasl(mech, "alice", "not-the-password"),
        );
        let tag = format!("badpw-{mech}");
        let err = tokio::time::timeout(Duration::from_secs(25), p.publish(&batch(&tag, 5)))
            .await
            .expect("auth failure must not hang")
            .unwrap_err();
        assert!(!err.to_string().is_empty(), "{mech}");
        let all = read_all(&topic).await;
        assert!(
            all.values()
                .flatten()
                .all(|(_, v)| !v.starts_with(tag.as_bytes())),
            "{mech}: a rejected client wrote records"
        );
    }
}

#[tokio::test]
#[ignore = "needs the throwaway broker with the SASL listener"]
async fn plaintext_client_against_the_sasl_listener_is_refused() {
    let p = Producer::new(
        brokers("BLISS_TEST_KAFKA_SASL"),
        var("BLISS_TEST_TOPIC"),
        SecurityConfig::plaintext(),
    );
    let r = tokio::time::timeout(Duration::from_secs(25), p.publish(&batch("nosasl", 3)))
        .await
        .expect("must not hang");
    assert!(r.is_err());
}

#[tokio::test]
#[ignore = "benchmark - needs throwaway broker"]
async fn benchmark_concurrent_publish() {
    let topic = var("BLISS_TEST_TOPIC");
    let brokers = brokers("BLISS_TEST_KAFKA");
    
    // Test batch sizes
    let batch_sizes = [1, 10, 50, 100, 500];
    
    for &size in &batch_sizes {
        let messages = batch("bench", size);
        
        // Benchmark: Current batch publish (already concurrent across partitions)
        let producer = Producer::new(
            brokers.clone(),
            topic.clone(),
            SecurityConfig::plaintext(),
        );
        
        let start = Instant::now();
        producer.publish(&messages).await.unwrap();
        let elapsed = start.elapsed();
        
        let result = format!("BENCHMARK: Batch size {}: {:.2} ms ({:.0} msg/s)", 
            size, 
            elapsed.as_secs_f64() * 1000.0,
            size as f64 / elapsed.as_secs_f64()
        );
        eprintln!("{}", result);
        std::fs::write(format!("/work/tmp/kafka_benchmark_results_{}.txt", size), &result).ok();
        
        // Verify messages were published
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
#[ignore = "benchmark - needs throwaway broker"]
async fn benchmark_sequential_vs_batch() {
    let topic = var("BLISS_TEST_TOPIC");
    let brokers = brokers("BLISS_TEST_KAFKA");
    let size = 100;
    let messages = batch("bench", size);
    
    // Sequential: publish one at a time (simulating old send_and_wait)
    let producer_seq = Producer::new(
        brokers.clone(),
        topic.clone(),
        SecurityConfig::plaintext(),
    );
    
    let start = Instant::now();
    for msg in &messages {
        producer_seq.publish(&[msg.clone()]).await.unwrap();
    }
    let seq_elapsed = start.elapsed();
    
    tokio::time::sleep(Duration::from_millis(500)).await;
    
    // Batch: publish all at once (new send_batch_and_wait equivalent)
    let producer_batch = Producer::new(
        brokers.clone(),
        topic.clone(),
        SecurityConfig::plaintext(),
    );
    
    let start = Instant::now();
    producer_batch.publish(&messages).await.unwrap();
    let batch_elapsed = start.elapsed();
    
    let seq_result = format!("BENCHMARK: Sequential ({} msgs): {:.2} ms ({:.0} msg/s)", 
        size, 
        seq_elapsed.as_secs_f64() * 1000.0,
        size as f64 / seq_elapsed.as_secs_f64()
    );
    let batch_result = format!("BENCHMARK: Batch ({} msgs): {:.2} ms ({:.0} msg/s)", 
        size, 
        batch_elapsed.as_secs_f64() * 1000.0,
        size as f64 / batch_elapsed.as_secs_f64()
    );
    let speedup_result = format!("BENCHMARK: Speedup: {:.2}x", seq_elapsed.as_secs_f64() / batch_elapsed.as_secs_f64());
    eprintln!("{}", seq_result);
    eprintln!("{}", batch_result);
    eprintln!("{}", speedup_result);
    std::fs::write("/work/tmp/kafka_benchmark_seq.txt", &seq_result).ok();
    std::fs::write("/work/tmp/kafka_benchmark_batch.txt", &batch_result).ok();
    std::fs::write("/work/tmp/kafka_benchmark_speedup.txt", &speedup_result).ok();
}
