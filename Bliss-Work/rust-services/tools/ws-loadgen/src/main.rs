//! `ws-loadgen`: N authenticated WebSocket clients against the ws-gateway, with a controlled ramp, a hold
//! period and a graceful close. Every client uses its OWN synthetic token (one identity per connection, from
//! `tools/ws-load/mint-tokens.py`) and sends an allowed `Origin`.
//!
//! What it measures, per run, as JSON on stdout:
//!   * handshake latency (TCP+upgrade, until HTTP 101) and `ready` latency (until the gateway's `ready` frame
//!     after our `hello`), as p50/p95/p99/max;
//!   * established / failed connections, unexpected disconnects during the hold;
//!   * `ready` identity correctness (the frame's userId/orgId must equal the token's sub/org_id);
//!   * delivery latency of injected events: frames carrying `sentAtMs` (epoch ms set by the publisher) are
//!     timed against the receive clock — same host, same clock, so no skew;
//!   * isolation violations: any frame whose `recipientId` is not this client's user, or whose `orgId` is not
//!     this client's organization, and duplicate `eventId`s per connection.
//!
//! Anything not measured here is reported by the driver script as NOT MEASURED; nothing is estimated.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use clap::Parser;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::Message;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// `ws://host:port/ws`
    #[arg(long)]
    url: String,
    /// JSONL of {"token","sub","org_id"}, one identity per connection (from mint-tokens.py)
    #[arg(long)]
    tokens: String,
    /// Number of concurrent connections (must not exceed the number of tokens)
    #[arg(long, default_value_t = 100)]
    connections: usize,
    /// Seconds over which connection starts are spread (controlled ramp-up)
    #[arg(long, default_value_t = 10)]
    ramp_seconds: u64,
    /// Seconds all established connections are held open after the ramp completes
    #[arg(long, default_value_t = 30)]
    hold_seconds: u64,
    /// Origin header to send (must be allowed by the gateway's WEB_ORIGIN)
    #[arg(long, default_value = "http://localhost:5173")]
    origin: String,
    /// Per-connection connect + ready timeout in seconds
    #[arg(long, default_value_t = 20)]
    timeout: u64,
    /// Write one JSON line per connection ({sub, org_id, event_ids}) here, for post-run isolation checks
    #[arg(long)]
    received_out: Option<String>,
}

#[derive(Deserialize, Clone)]
struct Identity {
    token: String,
    sub: String,
    org_id: String,
}

#[derive(Default)]
struct Tally {
    handshake_ms: Vec<u64>,
    ready_ms: Vec<u64>,
    delivery_ms: Vec<u64>,
    established: u64,
    connect_failed: u64,
    ready_identity_mismatch: u64,
    unexpected_disconnects: u64,
    frames: u64,
    by_type: BTreeMap<String, u64>,
    foreign_recipient_frames: u64,
    foreign_org_frames: u64,
    duplicate_event_ids: u64,
    first_error: Option<String>,
    event_ids: Vec<String>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn pct(sorted: &[u64], p: f64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    Some(sorted[idx.min(sorted.len() - 1)])
}

fn dist(mut v: Vec<u64>) -> serde_json::Value {
    v.sort_unstable();
    serde_json::json!({
        "n": v.len(), "p50": pct(&v, 0.50), "p95": pct(&v, 0.95), "p99": pct(&v, 0.99), "max": v.last(),
    })
}

async fn one(
    id: Identity,
    url: String,
    origin: String,
    timeout: Duration,
    hold_until: Instant,
    open: Arc<AtomicU64>,
) -> Tally {
    let mut t = Tally::default();
    let fail = |t: &mut Tally, e: String| {
        t.connect_failed += 1;
        t.first_error.get_or_insert(e);
    };

    let full = format!("{url}?token={}", id.token);
    let mut req = match full.into_client_request() {
        Ok(r) => r,
        Err(e) => {
            fail(&mut t, format!("bad url: {e}"));
            return t;
        }
    };
    match HeaderValue::from_str(&origin) {
        Ok(v) => {
            req.headers_mut().insert("Origin", v);
        }
        Err(e) => {
            fail(&mut t, format!("bad origin: {e}"));
            return t;
        }
    }

    let started = Instant::now();
    let mut ws = match tokio::time::timeout(timeout, connect_async(req)).await {
        Ok(Ok((ws, _))) => ws,
        Ok(Err(e)) => {
            // Never print the URL: it carries the token.
            let msg = e.to_string();
            fail(
                &mut t,
                format!("handshake: {}", msg.split('?').next().unwrap_or("error")),
            );
            return t;
        }
        Err(_) => {
            fail(&mut t, "handshake timeout".into());
            return t;
        }
    };
    t.handshake_ms.push(started.elapsed().as_millis() as u64);

    let hello_at = Instant::now();
    if ws
        .send(Message::Text(r#"{"type":"hello"}"#.to_string()))
        .await
        .is_err()
    {
        fail(&mut t, "send hello failed".into());
        return t;
    }

    let mut ready = false;
    let mut seen: HashSet<String> = HashSet::new();
    let ready_deadline = Instant::now() + timeout;
    open.fetch_add(1, Ordering::Relaxed);
    loop {
        let limit = if ready { hold_until } else { ready_deadline };
        let remaining = limit.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, ws.next()).await {
            Err(_) => break, // hold (or ready) period over
            Ok(None) | Ok(Some(Err(_))) => {
                if ready {
                    t.unexpected_disconnects += 1;
                } else {
                    fail(&mut t, "closed before ready".into());
                }
                open.fetch_sub(1, Ordering::Relaxed);
                return t;
            }
            Ok(Some(Ok(Message::Close(_)))) => {
                if ready {
                    t.unexpected_disconnects += 1;
                } else {
                    fail(&mut t, "closed before ready".into());
                }
                open.fetch_sub(1, Ordering::Relaxed);
                return t;
            }
            Ok(Some(Ok(Message::Text(txt)))) => {
                let rx = now_ms();
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) else {
                    continue;
                };
                let ty = v
                    .get("type")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if ty == "ready" && !ready {
                    ready = true;
                    t.established += 1;
                    t.ready_ms.push(hello_at.elapsed().as_millis() as u64);
                    let uid = v.get("userId").and_then(|x| x.as_str()).unwrap_or("");
                    let oid = v.get("orgId").and_then(|x| x.as_str()).unwrap_or("");
                    if uid != id.sub || oid != id.org_id {
                        t.ready_identity_mismatch += 1;
                    }
                    continue;
                }
                t.frames += 1;
                *t.by_type.entry(ty.clone()).or_default() += 1;
                if let Some(r) = v.get("recipientId").and_then(|x| x.as_str()) {
                    if r != id.sub {
                        t.foreign_recipient_frames += 1;
                    }
                }
                if let Some(o) = v.get("orgId").and_then(|x| x.as_str()) {
                    if o != id.org_id {
                        t.foreign_org_frames += 1;
                    }
                }
                if let Some(sent) = v.get("sentAtMs").and_then(|x| x.as_u64()) {
                    t.delivery_ms.push(rx.saturating_sub(sent));
                }
                if let Some(eid) = v.get("eventId").and_then(|x| x.as_str()) {
                    if ty != "presence.online" && ty != "presence.offline" {
                        if !seen.insert(eid.to_string()) {
                            t.duplicate_event_ids += 1;
                        } else {
                            t.event_ids.push(eid.to_string());
                        }
                    }
                }
            }
            Ok(Some(Ok(_))) => {} // ping/pong/binary: tungstenite answers pings on the next read
        }
    }
    let _ = ws.close(None).await;
    open.fetch_sub(1, Ordering::Relaxed);
    t
}

async fn run(a: Args) -> Result<()> {
    let ids: Vec<Identity> = std::fs::read_to_string(&a.tokens)
        .with_context(|| format!("read {}", a.tokens))?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).context("token line"))
        .collect::<Result<_>>()?;
    if a.connections > ids.len() {
        bail!(
            "--connections {} exceeds the {} tokens provided (one identity per connection)",
            a.connections,
            ids.len()
        );
    }
    let timeout = Duration::from_secs(a.timeout);
    let ramp = Duration::from_secs(a.ramp_seconds);
    let run_start = Instant::now();
    let hold_until = run_start + ramp + Duration::from_secs(a.hold_seconds);
    let open = Arc::new(AtomicU64::new(0));
    let peak = Arc::new(AtomicU64::new(0));

    // Peak-concurrency sampler (1 Hz).
    let (o2, p2) = (open.clone(), peak.clone());
    let sampler = tokio::spawn(async move {
        loop {
            p2.fetch_max(o2.load(Ordering::Relaxed), Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });

    let mut tasks = Vec::with_capacity(a.connections);
    for (i, id) in ids.iter().take(a.connections).cloned().enumerate() {
        let delay = if a.connections > 1 {
            ramp.mul_f64(i as f64 / a.connections as f64)
        } else {
            Duration::ZERO
        };
        let (url, origin, open) = (a.url.clone(), a.origin.clone(), open.clone());
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let me = id.clone();
            let t = one(id, url, origin, timeout, hold_until, open).await;
            (me, t)
        }));
    }

    let mut all = Tally::default();
    let mut received = Vec::new();
    for task in tasks {
        let (id, t) = task.await?;
        all.handshake_ms.extend(&t.handshake_ms);
        all.ready_ms.extend(&t.ready_ms);
        all.delivery_ms.extend(&t.delivery_ms);
        all.established += t.established;
        all.connect_failed += t.connect_failed;
        all.ready_identity_mismatch += t.ready_identity_mismatch;
        all.unexpected_disconnects += t.unexpected_disconnects;
        all.frames += t.frames;
        all.foreign_recipient_frames += t.foreign_recipient_frames;
        all.foreign_org_frames += t.foreign_org_frames;
        all.duplicate_event_ids += t.duplicate_event_ids;
        for (k, v) in t.by_type {
            *all.by_type.entry(k).or_default() += v;
        }
        if all.first_error.is_none() {
            all.first_error = t.first_error;
        }
        received.push(
            serde_json::json!({"sub": id.sub, "org_id": id.org_id, "event_ids": t.event_ids}),
        );
    }
    sampler.abort();

    if let Some(path) = &a.received_out {
        let mut s = String::new();
        for r in &received {
            s.push_str(&r.to_string());
            s.push('\n');
        }
        std::fs::write(path, s).with_context(|| format!("write {path}"))?;
    }

    let out = serde_json::json!({
        "url": a.url,
        "attempted": a.connections,
        "established": all.established,
        "connect_failed": all.connect_failed,
        "peak_concurrent": peak.load(Ordering::Relaxed),
        "unexpected_disconnects": all.unexpected_disconnects,
        "ramp_seconds": a.ramp_seconds,
        "hold_seconds": a.hold_seconds,
        "elapsed_seconds": (run_start.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        "handshake_ms": dist(all.handshake_ms),
        "ready_ms": dist(all.ready_ms),
        "delivery_ms": dist(all.delivery_ms),
        "frames_received": all.frames,
        "frames_by_type": all.by_type,
        "isolation": {
            "foreign_recipient_frames": all.foreign_recipient_frames,
            "foreign_org_frames": all.foreign_org_frames,
            "ready_identity_mismatch": all.ready_identity_mismatch,
            "duplicate_event_ids": all.duplicate_event_ids,
        },
        "first_error": all.first_error,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match run(Args::parse()).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ws-loadgen: {e:#}");
            std::process::ExitCode::from(2)
        }
    }
}
