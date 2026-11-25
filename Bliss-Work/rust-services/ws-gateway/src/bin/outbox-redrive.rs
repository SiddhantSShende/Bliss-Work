//! `outbox-redrive`: re-apply parked replay-outbox writes to Redis (port of `cmd/outbox-redrive`).
//!
//! Dry run by default; `--apply` performs the writes. Exit 0 = done, 1 = some recipient writes failed (run
//! again; the write is idempotent) or the topic could not be read, 2 = bad configuration.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::Parser;
use rdkafka::Offset;
use rdkafka::consumer::{Consumer, StreamConsumer};
use rdkafka::message::Message;
use rdkafka::topic_partition_list::TopicPartitionList;
use ws_gateway::delivery::park_topic_from_env;
use ws_gateway::redrive::{DEFAULT_CHUNK, DEFAULT_MAX_AGE, Disposition, Stats, classify};
use ws_gateway::router::{Keys, OUTBOX_MAX_ENTRIES, OUTBOX_TTL_SECONDS};

#[derive(Parser, Debug)]
#[command(name = "outbox-redrive")]
#[command(
    about = "Replay parked replay-outbox writes into Redis (dry run unless --apply / -apply)"
)]
struct Args {
    /// Perform the writes (default: dry run).
    #[arg(long)]
    apply: bool,
    /// Stop after this many parked records (0 = all).
    #[arg(long, default_value_t = 0)]
    max: usize,
    /// Parked topic (default: WS_FANOUT_PARK_TOPIC).
    #[arg(long)]
    topic: Option<String>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

fn fail(message: impl std::fmt::Display) -> ExitCode {
    eprintln!("{message}");
    ExitCode::from(2)
}

/// Go's `flag` package accepts `-apply`, `-max 100`, `-max=100` and `-topic x` as well as the double-dash
/// forms, and the runbook (`gateway.yml`) says "dry run, then -apply". clap would read `-apply` as the short
/// flags `-a -p -p -l -y`, so a single dash before one of OUR long names is rewritten to two.
fn normalize_args(args: impl Iterator<Item = String>) -> Vec<String> {
    args.enumerate()
        .map(|(index, arg)| {
            let name = arg.strip_prefix('-').filter(|rest| !rest.starts_with('-'));
            match name {
                Some(rest) if index > 0 => {
                    let flag = rest.split('=').next().unwrap_or("");
                    if matches!(flag, "apply" | "max" | "topic") {
                        format!("-{arg}")
                    } else {
                        arg
                    }
                }
                _ => arg,
            }
        })
        .collect()
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse_from(normalize_args(std::env::args()));
    tracing_subscriber::fmt().json().try_init().ok();

    let topic = match args.topic.filter(|topic| !topic.is_empty()) {
        Some(topic) => Some(topic),
        None => park_topic_from_env(std::env::var("WS_FANOUT_PARK_TOPIC").ok().as_deref()),
    };
    let Some(topic) = topic else {
        return fail("no parked topic configured (WS_FANOUT_PARK_TOPIC is empty)");
    };
    let brokers = std::env::var("KAFKA_BROKERS").unwrap_or_else(|_| "kafka:9092".to_owned());
    let security =
        match bliss_kafka::security::SecurityConfig::from_env(&bliss_config::Env::from_process()) {
            Ok(security) => security,
            Err(error) => return fail(format_args!("kafka security config invalid: {error}")),
        };
    // Go keys are hash-tagged only against a Redis Cluster, which the shared client cannot talk to.
    let redis_clustered = false;
    let redis_url = match ws_gateway::delivery::redis_url_from_env(
        std::env::var("REDIS_URL").ok().as_deref(),
    ) {
        Ok(url) => url,
        Err(error) => return fail(format_args!("redis: {error}")),
    };
    // A pipelined chunk of up to 500 recipients is 1,500 commands: the 250 ms authz-guard limit is wrong here.
    let mut redis_config = bliss_redis::RedisConfig::guard(redis_url);
    redis_config.connect_timeout = Duration::from_secs(2);
    redis_config.response_timeout = Duration::from_secs(10);
    let redis = match bliss_redis::Redis::open(redis_config) {
        Ok(redis) => redis,
        Err(error) => return fail(format_args!("redis: {error}")),
    };

    let mut client = rdkafka::ClientConfig::new();
    client
        .set("bootstrap.servers", &brokers)
        .set("group.id", "outbox-redrive")
        .set("enable.auto.commit", "false")
        .set("auto.offset.reset", "earliest");
    security.apply_to(&mut client);
    let consumer: StreamConsumer = match client.create() {
        Ok(consumer) => consumer,
        Err(error) => return fail(format_args!("open parked topic: {error}")),
    };
    let metadata = match consumer.fetch_metadata(Some(&topic), Duration::from_secs(10)) {
        Ok(metadata) => metadata,
        Err(error) => return fail(format_args!("open parked topic: {error}")),
    };
    let Some(topic_metadata) = metadata.topics().iter().find(|item| item.name() == topic) else {
        return fail(format_args!(
            "open parked topic: topic {topic} does not exist"
        ));
    };
    // The broker answers an unknown topic with a topic-level error and no partitions; Go's `ReadPartitions`
    // turns that into an error (exit 2) rather than a successful empty run.
    if let Some(code) = topic_metadata.error() {
        return fail(format_args!("open parked topic: {code:?}"));
    }
    // The end offsets observed NOW bound the run: a busy topic cannot keep the tool alive for ever.
    let mut ends: HashMap<i32, i64> = HashMap::new();
    let mut assignment = TopicPartitionList::new();
    for partition in topic_metadata.partitions() {
        let (low, high) =
            match consumer.fetch_watermarks(&topic, partition.id(), Duration::from_secs(10)) {
                Ok(marks) => marks,
                Err(error) => return fail(format_args!("open parked topic: {error}")),
            };
        if high > low {
            ends.insert(partition.id(), high);
            if let Err(error) =
                assignment.add_partition_offset(&topic, partition.id(), Offset::Offset(low))
            {
                return fail(format_args!("open parked topic: {error}"));
            }
        }
    }
    println!(
        "outbox-redrive [{}] topic={topic}",
        if args.apply { "APPLY" } else { "DRY RUN" }
    );

    let mut stats = Stats::default();
    let mut read_error = None;
    if !ends.is_empty() {
        if let Err(error) = consumer.assign(&assignment) {
            return fail(format_args!("open parked topic: {error}"));
        }
        let keys = Keys {
            clustered: redis_clustered,
        };
        while !ends.is_empty() && (args.max == 0 || stats.records < args.max) {
            let message = tokio::select! {
                _ = tokio::signal::ctrl_c() => { read_error = Some("interrupted".to_owned()); break; }
                received = tokio::time::timeout(Duration::from_secs(30), consumer.recv()) => match received {
                    Ok(Ok(message)) => message,
                    Ok(Err(error)) => { read_error = Some(format!("read parked topic: {error}")); break; }
                    Err(_) => { read_error = Some("read parked topic: timed out".to_owned()); break; }
                },
            };
            let partition = message.partition();
            if ends
                .get(&partition)
                .is_some_and(|end| message.offset() + 1 >= *end)
            {
                ends.remove(&partition);
            }
            stats.records += 1;
            match classify(
                message.payload().unwrap_or_default(),
                now_ms(),
                DEFAULT_MAX_AGE,
            ) {
                Disposition::Undecodable => stats.undecodable += 1,
                Disposition::Expired { recipients } => {
                    stats.recipients += recipients;
                    stats.expired += 1;
                }
                Disposition::Live(record) => {
                    stats.recipients += record.recipients.len();
                    let outbox = record.outbox_bytes();
                    for chunk in record.recipients.chunks(DEFAULT_CHUNK) {
                        if !args.apply {
                            stats.written += chunk.len();
                            continue;
                        }
                        let targets: Vec<String> =
                            chunk.iter().map(|user| keys.outbox(user)).collect();
                        match redis
                            .append_outbox_pipeline(
                                &targets,
                                record.score_ms,
                                &outbox,
                                OUTBOX_MAX_ENTRIES,
                                OUTBOX_TTL_SECONDS,
                            )
                            .await
                        {
                            Ok(per_key) => {
                                let failed = per_key.iter().filter(|error| error.is_some()).count();
                                stats.failed += failed;
                                stats.written += chunk.len() - failed;
                            }
                            Err(_) => stats.failed += chunk.len(),
                        }
                    }
                }
            }
        }
    }
    println!("{}", stats.report(args.apply));
    if let Some(error) = read_error {
        eprintln!("redrive: {error}");
        return ExitCode::FAILURE;
    }
    if stats.failed > 0 {
        eprintln!(
            "redrive: {} recipient writes failed; run again",
            stats.failed
        );
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::normalize_args;

    fn run(args: &[&str]) -> Vec<String> {
        normalize_args(args.iter().map(|arg| (*arg).to_owned()))
    }

    #[test]
    fn single_dash_go_style_flags_become_long_flags() {
        assert_eq!(
            run(&["x", "-apply", "-max", "100"]),
            ["x", "--apply", "--max", "100"]
        );
        assert_eq!(
            run(&["x", "-max=5", "-topic", "t"]),
            ["x", "--max=5", "--topic", "t"]
        );
        assert_eq!(run(&["x", "--apply", "-h"]), ["x", "--apply", "-h"]);
        assert_eq!(
            run(&["x", "-max", "-1"]),
            ["x", "--max", "-1"],
            "a value is never rewritten"
        );
    }
}
