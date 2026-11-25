//! The sweep loop's failure handling (`runSweep` in the Go `main.go`): what is logged (event
//! names, field names, field order), what is counted, and what is carried to the next tick.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bliss_observability::log::{Dialect, Logger};
use bliss_observability::time::UtcTime;
use sticky_relay::metrics::Metrics;
use sticky_relay::relay::{
    PinSource, RefreshSink, Relay, SWEEP_TIMEOUT, Shutdown, shutdown_channel,
};
use sticky_relay::sweep::{Pin, Refresh};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    /// The log lines with the (fixed) time stripped, so the assertions read as events.
    fn events(&self) -> Vec<String> {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(|l| l.replace("{\"time\":\"2026-11-17T10:00:00.123456789Z\",", "{"))
            .collect()
    }
}

type Page = Result<Vec<Pin>, String>;

#[derive(Clone, Default)]
struct Source {
    pages: Arc<Mutex<VecDeque<Page>>>,
    calls: Arc<Mutex<Vec<(Duration, i64)>>>,
}

impl PinSource for Source {
    async fn undelivered(&self, older_than: Duration, limit: i64) -> Result<Vec<Pin>, String> {
        self.calls.lock().unwrap().push((older_than, limit));
        self.pages
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(Vec::new()))
    }
}

#[derive(Clone, Default)]
struct Sink {
    results: Arc<Mutex<VecDeque<Result<(), String>>>>,
    sent: Arc<Mutex<Vec<Vec<Refresh>>>>,
    dry: bool,
    hang: bool,
}

impl RefreshSink for Sink {
    async fn publish(&self, refreshes: &[Refresh], _now: UtcTime) -> Result<(), String> {
        if self.hang {
            std::future::pending::<()>().await;
        }
        self.sent.lock().unwrap().push(refreshes.to_vec());
        self.results.lock().unwrap().pop_front().unwrap_or(Ok(()))
    }

    fn dry_run(&self) -> bool {
        self.dry
    }
}

fn pin(org: &str, who: &str, attempts: i64) -> Pin {
    Pin {
        task_id: "t".into(),
        org_id: org.into(),
        assignee_id: who.into(),
        delivery_attempts: attempts,
    }
}

struct Rig {
    relay: Relay<Source, Sink>,
    log: Capture,
    metrics: Arc<Metrics>,
    src: Source,
    sink: Sink,
    shutdown: Shutdown,
    stop: tokio::sync::watch::Sender<bool>,
}

fn rig(sink: Sink) -> Rig {
    let log = Capture::default();
    let logger = Logger::builder(Dialect::Slog, 0)
        .sink(Box::new(log.clone()))
        .clock(|| UtcTime::new(1_794_909_600, 123_456_789))
        .build();
    let metrics = Arc::new(Metrics::new());
    let src = Source::default();
    let relay = Relay::new(
        Duration::from_secs(300),
        100,
        src.clone(),
        sink.clone(),
        logger,
        Arc::clone(&metrics),
    )
    .with_clock(|| UtcTime::new(1_794_909_600, 0));
    let (stop, shutdown) = shutdown_channel();
    Rig {
        relay,
        log,
        metrics,
        src,
        sink,
        shutdown,
        stop,
    }
}

fn counter(m: &Metrics, name: &str) -> String {
    let text = String::from_utf8(m.render()).unwrap();
    text.lines()
        .find(|l| l.starts_with(name) && !l.starts_with('#'))
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn nothing_to_do_is_a_silent_success() {
    let mut r = rig(Sink::default());
    r.relay.run_sweep(&mut r.shutdown).await;
    assert!(r.log.events().is_empty());
    assert_eq!(
        (
            counter(&r.metrics, "sticky_relay_sweeps_total"),
            counter(&r.metrics, "sticky_relay_pins_claimed_total")
        ),
        ("1".into(), "0".into())
    );
    assert_ne!(
        counter(
            &r.metrics,
            "sticky_relay_last_successful_sweep_timestamp_seconds"
        ),
        "0"
    );
    assert_eq!(
        r.src.calls.lock().unwrap().as_slice(),
        [(Duration::from_secs(300), 100)]
    );
}

#[tokio::test]
async fn a_fetch_failure_is_logged_counted_and_not_a_success() {
    let mut r = rig(Sink::default());
    r.src
        .pages
        .lock()
        .unwrap()
        .push_back(Err("sticky-svc returned 403: nope".into()));
    r.relay.run_sweep(&mut r.shutdown).await;
    assert_eq!(
        r.log.events(),
        [r#"{"level":"WARN","msg":"sweep_fetch_failed","error":"sticky-svc returned 403: nope"}"#]
    );
    assert_eq!(
        counter(&r.metrics, "sticky_relay_fetch_failures_total"),
        "1"
    );
    assert_eq!(
        counter(
            &r.metrics,
            "sticky_relay_last_successful_sweep_timestamp_seconds"
        ),
        "0"
    );
}

#[tokio::test]
async fn pins_that_are_all_past_the_cap_are_claimed_but_not_nudged() {
    let mut r = rig(Sink::default());
    r.src
        .pages
        .lock()
        .unwrap()
        .push_back(Ok(vec![pin("o", "a", 13), pin("o", "b", 40)]));
    r.relay.run_sweep(&mut r.shutdown).await;
    assert_eq!(
        r.log.events(),
        [r#"{"level":"INFO","msg":"sweep_no_nudges_due","claimed":2}"#]
    );
    assert_eq!(
        (
            counter(&r.metrics, "sticky_relay_pins_claimed_total"),
            counter(&r.metrics, "sticky_relay_nudges_published_total")
        ),
        ("2".into(), "0".into())
    );
    assert!(r.sink.sent.lock().unwrap().is_empty());
    assert_ne!(
        counter(
            &r.metrics,
            "sticky_relay_last_successful_sweep_timestamp_seconds"
        ),
        "0"
    );
}

#[tokio::test]
async fn a_successful_publish() {
    let mut r = rig(Sink::default());
    r.src.pages.lock().unwrap().push_back(Ok(vec![
        pin("o", "a", 1),
        pin("o", "a", 2),
        pin("o", "b", 1),
    ]));
    r.relay.run_sweep(&mut r.shutdown).await;
    assert_eq!(
        r.log.events(),
        [
            r#"{"level":"INFO","msg":"sweep_published","refreshes":2,"pins_claimed":3,"dry_run":false}"#
        ]
    );
    assert_eq!(
        (
            counter(&r.metrics, "sticky_relay_pins_claimed_total"),
            counter(&r.metrics, "sticky_relay_nudges_published_total")
        ),
        ("3".into(), "2".into())
    );
    let sent = r.sink.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]
            .iter()
            .map(|x| (x.assignee_id.as_str(), x.pin_count))
            .collect::<Vec<_>>(),
        [("a", 2), ("b", 1)]
    );
    assert!(r.relay.pending().is_empty());
}

#[tokio::test]
async fn dry_run_is_reported_and_counted_like_a_publish() {
    let mut r = rig(Sink {
        dry: true,
        ..Sink::default()
    });
    r.src
        .pages
        .lock()
        .unwrap()
        .push_back(Ok(vec![pin("o", "a", 1)]));
    r.relay.run_sweep(&mut r.shutdown).await;
    assert_eq!(
        r.log.events(),
        [
            r#"{"level":"INFO","msg":"sweep_published","refreshes":1,"pins_claimed":1,"dry_run":true}"#
        ]
    );
    assert_eq!(
        counter(&r.metrics, "sticky_relay_nudges_published_total"),
        "1"
    );
}

#[tokio::test]
async fn claimed_nudges_survive_a_kafka_outage_and_go_out_before_anything_new_is_claimed() {
    let mut r = rig(Sink::default());
    r.src
        .pages
        .lock()
        .unwrap()
        .push_back(Ok(vec![pin("o", "a", 1)]));
    r.sink.results.lock().unwrap().extend([
        Err("kafka down".into()),
        Err("still down".into()),
        Ok(()),
    ]);

    // Tick 1: claimed, publish fails -> kept.
    r.relay.run_sweep(&mut r.shutdown).await;
    assert_eq!(r.relay.pending().len(), 1);
    // Tick 2: retry fails -> nothing new may be claimed.
    r.relay.run_sweep(&mut r.shutdown).await;
    assert_eq!(
        r.src.calls.lock().unwrap().len(),
        1,
        "no fetch while nudges are pending"
    );
    // Tick 3: retry succeeds, THEN the fetch happens in the same tick.
    r.src
        .pages
        .lock()
        .unwrap()
        .push_back(Ok(vec![pin("o", "z", 1)]));
    r.relay.run_sweep(&mut r.shutdown).await;
    assert!(r.relay.pending().is_empty());
    assert_eq!(r.src.calls.lock().unwrap().len(), 2);

    assert_eq!(
        r.log.events(),
        [
            r#"{"level":"WARN","msg":"sweep_publish_failed","error":"kafka down","refreshes":1}"#,
            r#"{"level":"WARN","msg":"sweep_publish_retry_failed","error":"still down","refreshes":1}"#,
            r#"{"level":"INFO","msg":"sweep_published_pending","refreshes":1,"dry_run":false}"#,
            r#"{"level":"INFO","msg":"sweep_published","refreshes":1,"pins_claimed":1,"dry_run":false}"#,
        ]
    );
    assert_eq!(
        counter(&r.metrics, "sticky_relay_publish_failures_total"),
        "2"
    );
    assert_eq!(
        counter(&r.metrics, "sticky_relay_nudges_published_total"),
        "2"
    );
    assert_eq!(counter(&r.metrics, "sticky_relay_sweeps_total"), "3");
    // The same nudges were re-sent each time, not rebuilt from a new fetch.
    let sent = r.sink.sent.lock().unwrap().clone();
    assert_eq!(
        (sent[0].clone(), sent[1].clone(), sent[2].clone()),
        (sent[0].clone(), sent[0].clone(), sent[0].clone())
    );
}

#[tokio::test(start_paused = true)]
async fn a_hung_dependency_is_cut_off_at_thirty_seconds() {
    let mut r = rig(Sink {
        hang: true,
        ..Sink::default()
    });
    r.src
        .pages
        .lock()
        .unwrap()
        .push_back(Ok(vec![pin("o", "a", 1)]));
    let started = tokio::time::Instant::now();
    r.relay.run_sweep(&mut r.shutdown).await;
    assert_eq!(started.elapsed(), SWEEP_TIMEOUT);
    assert_eq!(
        r.log.events(),
        [
            r#"{"level":"WARN","msg":"sweep_publish_failed","error":"context deadline exceeded","refreshes":1}"#
        ]
    );
    assert_eq!(r.relay.pending().len(), 1);
}

#[tokio::test]
async fn a_sweep_that_starts_after_shutdown_fails_its_fetch_like_a_cancelled_context() {
    let mut r = rig(Sink::default());
    r.src
        .pages
        .lock()
        .unwrap()
        .push_back(Ok(vec![pin("o", "a", 1)]));
    r.stop.send(true).unwrap();
    r.relay.run_sweep(&mut r.shutdown).await;
    assert_eq!(
        r.log.events(),
        [r#"{"level":"WARN","msg":"sweep_fetch_failed","error":"context canceled"}"#]
    );
    assert_eq!(
        counter(&r.metrics, "sticky_relay_fetch_failures_total"),
        "1"
    );
    assert!(
        r.sink.sent.lock().unwrap().is_empty(),
        "nothing may be claimed or published after shutdown"
    );
}

#[tokio::test(start_paused = true)]
async fn shutdown_during_a_publish_cancels_it_and_keeps_the_claimed_nudges() {
    let mut r = rig(Sink {
        hang: true,
        ..Sink::default()
    });
    r.src
        .pages
        .lock()
        .unwrap()
        .push_back(Ok(vec![pin("o", "a", 1)]));
    let stop = r.stop.clone();
    let started = tokio::time::Instant::now();
    tokio::join!(r.relay.run_sweep(&mut r.shutdown), async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        stop.send(true).unwrap();
    });
    assert_eq!(started.elapsed(), Duration::from_secs(5));
    assert_eq!(
        r.log.events(),
        [
            r#"{"level":"WARN","msg":"sweep_publish_failed","error":"context canceled","refreshes":1}"#
        ]
    );
    assert_eq!(r.relay.pending().len(), 1);
}
