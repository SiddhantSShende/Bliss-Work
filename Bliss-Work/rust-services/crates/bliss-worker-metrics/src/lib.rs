//! Worker runtime metrics. Definitions match the Python (`outbox_dlq/worker_metrics.py`) and Go
//! (`shared/workermetrics`) implementations; see `docs/OBSERVABILITY-ALERTS.md (Worker metrics section)`.
//!
//! | series | type | meaning |
//! |---|---|---|
//! | `worker_queue_depth{service,worker,runtime}` | gauge | items waiting for a worker; the last value the worker reported |
//! | `worker_cpu_seconds_total{service,worker="process",runtime}` | counter | cumulative user+system CPU of the PROCESS, from `/proc/self/stat` |
//! | `worker_rss_bytes{service,worker="process",runtime}` | gauge | resident set of the PROCESS, from `/proc/self/status` `VmRSS` |
//!
//! CPU and RSS are process-level (one series per process, not per worker, so two workers in one process are
//! not double counted) and are refreshed by [`spawn_process_sampler`] every [`SAMPLE_INTERVAL`], with the
//! `/proc` reads on the blocking pool so no async worker ever blocks on them. Linux only: where `/proc` is
//! missing the series are not emitted (a different quantity is never substituted).
//!
//! Known limitation: the `metrics` crate's counters are `u64`, so CPU is exported at whole-second resolution
//! (`floor(total)`). The error never accumulates — each sample sets the absolute floor — and is below one second
//! at any moment. CPU ticks use the Linux userspace `USER_HZ`, a kernel ABI constant of 100.

use std::sync::OnceLock;
use std::time::Duration;

pub const QUEUE_DEPTH: &str = "worker_queue_depth";
pub const CPU_SECONDS: &str = "worker_cpu_seconds_total";
pub const RSS_BYTES: &str = "worker_rss_bytes";
pub const RUNTIME: &str = "rust";
/// How often CPU and RSS are refreshed.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(15);

/// Linux `USER_HZ` (clock ticks per second in `/proc/<pid>/stat`): fixed at 100 for userspace.
const USER_HZ: f64 = 100.0;

/// Cumulative user+system CPU seconds from the contents of `/proc/<pid>/stat`.
///
/// Field 2 (`comm`) may contain spaces and parentheses, so fields are counted after the LAST `)`:
/// `state` is then field 3 and `utime`/`stime` are fields 14/15 (zero-based 11 and 12 after the paren).
pub fn cpu_seconds_from_stat(stat: &str) -> Option<f64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut f = rest.split_whitespace();
    let utime: u64 = f.nth(11)?.parse().ok()?;
    let stime: u64 = f.next()?.parse().ok()?;
    Some((utime + stime) as f64 / USER_HZ)
}

/// Resident set size in bytes from the contents of `/proc/<pid>/status` (`VmRSS:  1234 kB`).
pub fn rss_bytes_from_status(status: &str) -> Option<u64> {
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}

/// Read both values for this process. `None` for a value that cannot be measured.
pub fn read_process() -> (Option<f64>, Option<u64>) {
    let cpu = std::fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|s| cpu_seconds_from_stat(&s));
    let rss = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| rss_bytes_from_status(&s));
    (cpu, rss)
}

/// Publish one process sample under `service`. Counter updates use `absolute`, so a late or repeated sample can
/// never move the counter backwards.
pub fn record_process(service: &'static str, cpu: Option<f64>, rss: Option<u64>) {
    if let Some(cpu) = cpu {
        metrics::counter!(CPU_SECONDS, "service" => service, "worker" => "process", "runtime" => RUNTIME)
            .absolute(cpu.max(0.0).floor() as u64);
    }
    if let Some(rss) = rss {
        metrics::gauge!(RSS_BYTES, "service" => service, "worker" => "process", "runtime" => RUNTIME)
            .set(rss as f64);
    }
}

/// Sample this process now (blocking `/proc` reads; call from the blocking pool or a test).
pub fn sample_process(service: &'static str) {
    let (cpu, rss) = read_process();
    record_process(service, cpu, rss);
}

/// Start the process sampler once per process (idempotent). Must be called inside a Tokio runtime.
pub fn spawn_process_sampler(service: &'static str) {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(SAMPLE_INTERVAL);
        loop {
            tick.tick().await;
            // /proc reads are tiny but still blocking syscalls: keep them off the async workers.
            let _ = tokio::task::spawn_blocking(move || sample_process(service)).await;
        }
    });
}

/// Record the current depth of one worker's queue.
pub fn set_queue_depth(service: &'static str, worker: &'static str, depth: u64) {
    metrics::gauge!(QUEUE_DEPTH, "service" => service, "worker" => worker, "runtime" => RUNTIME)
        .set(depth as f64);
}

#[cfg(test)]
mod tests {
    use super::*;
    use metrics_exporter_prometheus::PrometheusBuilder;

    fn render_with<F: FnOnce()>(f: F) -> String {
        let recorder = PrometheusBuilder::new().build_recorder();
        let handle = recorder.handle();
        metrics::with_local_recorder(&recorder, f);
        handle.render()
    }

    // pid (comm) S ppid pgrp session tty tpgid flags minflt cminflt majflt cmajflt utime stime ...
    const STAT: &str = "42 (we ird) name)) S 1 42 42 0 -1 4194560 100 0 0 0 250 75 0 0 20 0 1 0 5 1000 100 18446744073709551615";

    #[test]
    fn parses_utime_plus_stime_even_when_comm_has_spaces_and_parens() {
        assert_eq!(cpu_seconds_from_stat(STAT), Some(3.25));
    }

    #[test]
    fn rejects_malformed_stat() {
        assert_eq!(cpu_seconds_from_stat(""), None);
        assert_eq!(cpu_seconds_from_stat("1 (x) S 1 2"), None);
        assert_eq!(
            cpu_seconds_from_stat("1 (x) S a b c d e f g h i j k l m"),
            None
        );
    }

    #[test]
    fn parses_vmrss_in_bytes() {
        let status = "Name:\tx\nVmPeak:\t 9999 kB\nVmRSS:\t   2048 kB\nThreads:\t3\n";
        assert_eq!(rss_bytes_from_status(status), Some(2048 * 1024));
        assert_eq!(rss_bytes_from_status("Name:\tx\n"), None);
        assert_eq!(rss_bytes_from_status("VmRSS:\tabc kB\n"), None);
    }

    #[test]
    fn exposes_three_metrics_with_only_the_bounded_labels() {
        let out = render_with(|| {
            record_process("svc", Some(3.25), Some(4096));
            set_queue_depth("svc", "outbox", 3);
        });
        assert!(
            out.contains("# TYPE worker_cpu_seconds_total counter"),
            "{out}"
        );
        assert!(out.contains("# TYPE worker_rss_bytes gauge"), "{out}");
        assert!(out.contains("# TYPE worker_queue_depth gauge"), "{out}");
        assert!(
            out.contains(
                "worker_cpu_seconds_total{service=\"svc\",worker=\"process\",runtime=\"rust\"} 3"
            ),
            "{out}"
        );
        assert!(
            out.contains(
                "worker_rss_bytes{service=\"svc\",worker=\"process\",runtime=\"rust\"} 4096"
            ),
            "{out}"
        );
        assert!(
            out.contains(
                "worker_queue_depth{service=\"svc\",worker=\"outbox\",runtime=\"rust\"} 3"
            ),
            "{out}"
        );
    }

    #[test]
    fn queue_depth_rises_falls_and_returns_to_zero() {
        for depth in [5u64, 9, 2, 0] {
            let out = render_with(|| set_queue_depth("svc", "outbox", depth));
            assert!(
                out.contains(&format!("worker_queue_depth{{service=\"svc\",worker=\"outbox\",runtime=\"rust\"}} {depth}")),
                "{out}"
            );
        }
    }

    #[test]
    fn unmeasurable_values_emit_no_series() {
        let out = render_with(|| record_process("svc", None, None));
        assert!(!out.contains("worker_cpu_seconds_total"), "{out}");
        assert!(!out.contains("worker_rss_bytes"), "{out}");
    }

    #[test]
    fn cpu_counter_never_goes_backwards() {
        let recorder = PrometheusBuilder::new().build_recorder();
        let handle = recorder.handle();
        metrics::with_local_recorder(&recorder, || {
            record_process("svc", Some(10.0), None);
            record_process("svc", Some(4.0), None); // a stale/late sample
        });
        assert!(
            handle.render().contains("runtime=\"rust\"} 10"),
            "{}",
            handle.render()
        );
    }

    #[test]
    fn real_process_reads_are_plausible_and_cpu_is_cpu_not_wall_clock() {
        let (cpu0, rss) = read_process();
        let (cpu0, rss) = (cpu0.expect("/proc/self/stat"), rss.expect("VmRSS"));
        assert!(rss > 1_000_000, "rss {rss}");
        std::thread::sleep(Duration::from_millis(300)); // wall time only
        let idle = read_process().0.expect("cpu") - cpu0;
        assert!(idle < 0.15, "idle sleep consumed {idle}s of CPU");
        let end = std::time::Instant::now() + Duration::from_millis(300);
        let mut x = 0u64;
        while std::time::Instant::now() < end {
            x = x.wrapping_add(1);
        }
        assert!(x > 0);
        let busy = read_process().0.expect("cpu") - cpu0;
        assert!(busy >= 0.2, "busy loop registered only {busy}s");
    }

    #[test]
    fn concurrent_updates_and_samples_are_safe() {
        let recorder = PrometheusBuilder::new().build_recorder();
        let handle = recorder.handle();
        metrics::with_local_recorder(&recorder, || {
            std::thread::scope(|s| {
                for n in 0..8u64 {
                    s.spawn(move || {
                        for i in 0..500 {
                            set_queue_depth("svc", "outbox", n * 1000 + i);
                        }
                    });
                }
            });
        });
        let _ = handle.render();
    }

    #[tokio::test]
    async fn sampler_start_is_idempotent() {
        spawn_process_sampler("svc");
        spawn_process_sampler("svc");
    }
}
