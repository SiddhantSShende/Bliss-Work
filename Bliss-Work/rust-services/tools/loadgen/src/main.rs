//! `loadgen`: N concurrent workers send the same request in a closed loop for a
//! fixed time and report throughput and latency percentiles as JSON.
//!
//! ```text
//! loadgen --url http://rust-default:9000 --target /healthz --connections 32 --duration 10
//! loadgen --url http://rust-default:9000 --target '/convert?kind=docx' --method POST \
//!         --body-file fixtures/fixture.docx --connections 2 --duration 20
//! ```
//!
//! Every request uses a fresh connection, so connection setup is part of what is
//! measured and both implementations are treated identically (the legacy server
//! closes the connection after every error response anyway).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::Parser;
use golden_capture::wire;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// `http://host:port`
    #[arg(long)]
    url: String,
    #[arg(long, default_value = "/healthz")]
    target: String,
    #[arg(long, default_value = "GET")]
    method: String,
    #[arg(long)]
    body_file: Option<PathBuf>,
    #[arg(long, default_value_t = 16)]
    connections: usize,
    /// Seconds of load.
    #[arg(long, default_value_t = 10)]
    duration: u64,
    /// Per-request timeout in seconds.
    #[arg(long, default_value_t = 120)]
    timeout: u64,
}

struct Tally {
    latencies_us: Vec<u64>,
    statuses: BTreeMap<u16, u64>,
    errors: u64,
}

fn percentile(sorted: &[u64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)] as f64 / 1000.0
}

async fn run(args: Args) -> Result<()> {
    let addr = args
        .url
        .strip_prefix("http://")
        .context("only http:// URLs")?
        .trim_end_matches('/')
        .to_owned();
    let body = match &args.body_file {
        Some(p) => std::fs::read(p).with_context(|| format!("reading {}", p.display()))?,
        None => Vec::new(),
    };
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n",
        args.method, args.target
    );
    if args.method == "POST" {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");

    let deadline = Instant::now() + Duration::from_secs(args.duration);
    let started = Instant::now();
    let mut workers = Vec::new();
    for _ in 0..args.connections {
        let (addr, head, body) = (addr.clone(), head.clone().into_bytes(), body.clone());
        let timeout = Duration::from_secs(args.timeout);
        workers.push(tokio::spawn(async move {
            let mut t = Tally {
                latencies_us: Vec::new(),
                statuses: BTreeMap::new(),
                errors: 0,
            };
            while Instant::now() < deadline {
                let t0 = Instant::now();
                match wire::exchange(&addr, head.clone(), body.clone(), true, false, timeout).await
                {
                    Ok(r) => {
                        t.latencies_us.push(t0.elapsed().as_micros() as u64);
                        *t.statuses.entry(r.status).or_insert(0) += 1;
                    }
                    Err(_) => t.errors += 1,
                }
            }
            t
        }));
    }
    let mut all = Tally {
        latencies_us: Vec::new(),
        statuses: BTreeMap::new(),
        errors: 0,
    };
    for w in workers {
        let t = w.await?;
        all.latencies_us.extend(t.latencies_us);
        all.errors += t.errors;
        for (s, n) in t.statuses {
            *all.statuses.entry(s).or_insert(0) += n;
        }
    }
    let elapsed = started.elapsed().as_secs_f64();
    all.latencies_us.sort_unstable();
    let n = all.latencies_us.len();
    let out = serde_json::json!({
        "url": args.url, "target": args.target, "method": args.method,
        "connections": args.connections, "duration_s": (elapsed * 100.0).round() / 100.0,
        "requests": n, "errors": all.errors,
        "rps": ((n as f64 / elapsed) * 10.0).round() / 10.0,
        "latency_ms": {
            "p50": percentile(&all.latencies_us, 0.50), "p95": percentile(&all.latencies_us, 0.95),
            "p99": percentile(&all.latencies_us, 0.99), "max": all.latencies_us.last().map_or(0.0, |v| *v as f64 / 1000.0),
        },
        "statuses": all.statuses,
    });
    println!("{out}");
    Ok(())
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match run(Args::parse()).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("loadgen: {e:#}");
            std::process::ExitCode::from(2)
        }
    }
}
