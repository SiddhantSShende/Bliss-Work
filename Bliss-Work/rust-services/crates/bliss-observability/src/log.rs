//! Structured logging in the two legacy dialects.
//!
//! ```text
//! slog      {"time":"2026-11-17T10:00:00.123456789Z","level":"INFO","msg":"swept","claimed":3}
//! structlog {"claimed": 3, "event": "swept", "request_id": "ab12", "level": "info", "timestamp": "2026-11-17T10:00:00.123456Z"}
//! ```
//!
//! Choose the dialect of the service being replaced. Field names, key order, escaping and number
//! formatting are the legacy ones (verified byte for byte in `tests/golden.rs`).

use std::io::Write;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};

use crate::time::UtcTime;
use crate::{gojson, pyjson};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
    /// Python `critical`; in slog this is level 12, which the real handler prints `ERROR+4`.
    Critical,
}

impl Level {
    /// Numeric value on slog's scale (`DEBUG` -4, `INFO` 0, `WARN` 4, `ERROR` 8).
    pub fn slog_value(self) -> i32 {
        match self {
            Level::Debug => -4,
            Level::Info => 0,
            Level::Warn => 4,
            Level::Error => 8,
            Level::Critical => 12,
        }
    }

    /// Numeric value on Python `logging`'s scale (10, 20, 30, 40, 50).
    pub fn python_value(self) -> i32 {
        match self {
            Level::Debug => 10,
            Level::Info => 20,
            Level::Warn => 30,
            Level::Error => 40,
            Level::Critical => 50,
        }
    }

    fn slog_name(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
            Level::Critical => "ERROR+4",
        }
    }

    fn python_name(self) -> &'static str {
        match self {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warning",
            Level::Error => "error",
            Level::Critical => "critical",
        }
    }
}

/// `getattr(logging, level.upper(), logging.INFO)` for the names that are levels; anything else
/// is INFO. (Python also crashes at startup for the few non-level attributes of `logging`, such
/// as `BASIC_FORMAT`; a Rust service falls back to INFO instead of refusing to start.)
pub fn python_level_threshold(name: &str) -> i32 {
    match name.to_uppercase().as_str() {
        "CRITICAL" | "FATAL" => 50,
        "ERROR" => 40,
        "WARNING" | "WARN" => 30,
        "INFO" => 20,
        "DEBUG" => 10,
        "NOTSET" => 0,
        _ => 20,
    }
}

/// One Go `slog` JSON line (no trailing newline). `fields` are written in order; a repeated key
/// is written again (as slog does). Arrays and objects are written with `encoding/json` rules.
pub fn render_slog(time: UtcTime, level: Level, msg: &str, fields: &[(&str, Value)]) -> String {
    let mut out = String::with_capacity(96 + msg.len());
    out.push_str("{\"time\":\"");
    out.push_str(&time.rfc3339_nano());
    out.push_str("\",\"level\":\"");
    out.push_str(level.slog_name());
    out.push_str("\",\"msg\":");
    gojson::slog_string(&mut out, msg);
    for (k, v) in fields {
        out.push(',');
        gojson::slog_string(&mut out, k);
        out.push(':');
        gojson::attr_value(&mut out, v);
    }
    out.push('}');
    out
}

/// One Python `structlog` JSON line (no trailing newline), built the way the shared processor
/// chain builds it: the event dict starts as the keyword fields, `event` is assigned, context
/// variables are added only if absent (`setdefault`), then `level` and `timestamp` are assigned.
/// Assigning an existing key keeps its position and replaces its value, exactly like a Python
/// dict, so a field named `level` or `timestamp` stays where it was but carries the real value.
pub fn render_structlog(
    time: UtcTime,
    level: Level,
    msg: &str,
    fields: &[(&str, Value)],
    context: &[(&str, Value)],
) -> String {
    let mut dict: Map<String, Value> = Map::new();
    for (k, v) in fields {
        dict.insert((*k).to_owned(), v.clone());
    }
    dict.insert("event".to_owned(), Value::String(msg.to_owned()));
    for (k, v) in context {
        dict.entry((*k).to_owned()).or_insert_with(|| v.clone());
    }
    dict.insert(
        "level".to_owned(),
        Value::String(level.python_name().to_owned()),
    );
    dict.insert("timestamp".to_owned(), Value::String(time.iso_micros()));
    let mut out = String::with_capacity(128 + msg.len());
    pyjson::value(&mut out, &Value::Object(dict));
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Slog,
    Structlog,
}

type Sink = Mutex<Box<dyn Write + Send>>;
type Clock = Box<dyn Fn() -> UtcTime + Send + Sync>;

struct Inner {
    dialect: Dialect,
    threshold: i32,
    sink: Sink,
    clock: Clock,
}

/// A cheap-to-clone logger. Lines are written whole (one `write_all` under a lock), so
/// concurrent tasks never interleave inside a line.
#[derive(Clone)]
pub struct Logger {
    inner: Arc<Inner>,
}

/// Configures a [`Logger`]; the defaults are stdout and the system clock.
pub struct LoggerBuilder {
    dialect: Dialect,
    threshold: i32,
    sink: Box<dyn Write + Send>,
    clock: Clock,
}

impl LoggerBuilder {
    /// Write somewhere other than stdout (tests).
    pub fn sink(mut self, sink: Box<dyn Write + Send>) -> Self {
        self.sink = sink;
        self
    }

    /// Use a fixed clock (tests).
    pub fn clock(mut self, clock: impl Fn() -> UtcTime + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    pub fn build(self) -> Logger {
        Logger {
            inner: Arc::new(Inner {
                dialect: self.dialect,
                threshold: self.threshold,
                sink: Mutex::new(self.sink),
                clock: self.clock,
            }),
        }
    }
}

impl Logger {
    pub fn builder(dialect: Dialect, threshold: i32) -> LoggerBuilder {
        LoggerBuilder {
            dialect,
            threshold,
            sink: Box::new(std::io::stdout()),
            clock: Box::new(UtcTime::now),
        }
    }

    /// Go slog dialect on stdout; `threshold` on slog's scale (a line is written when
    /// `level >= threshold`).
    pub fn slog(threshold: i32) -> Self {
        Self::builder(Dialect::Slog, threshold).build()
    }

    /// Python structlog dialect on stdout; `threshold` on Python `logging`'s scale.
    pub fn structlog(threshold: i32) -> Self {
        Self::builder(Dialect::Structlog, threshold).build()
    }

    pub fn dialect(&self) -> Dialect {
        self.inner.dialect
    }

    pub fn enabled(&self, level: Level) -> bool {
        let v = match self.inner.dialect {
            Dialect::Slog => level.slog_value(),
            Dialect::Structlog => level.python_value(),
        };
        v >= self.inner.threshold
    }

    pub fn log(&self, level: Level, msg: &str, fields: &[(&str, Value)]) {
        if !self.enabled(level) {
            return;
        }
        let now = (self.inner.clock)();
        let mut line = match self.inner.dialect {
            Dialect::Slog => render_slog(now, level, msg, fields),
            Dialect::Structlog => {
                // The request id of the current task, if any (structlog's bound contextvars).
                let rid = bliss_error::request_id::current();
                let ctx: Vec<(&str, Value)> = if rid.is_empty() {
                    Vec::new()
                } else {
                    vec![("request_id", Value::String(rid))]
                };
                render_structlog(now, level, msg, fields, &ctx)
            }
        };
        line.push('\n');
        if let Ok(mut sink) = self.inner.sink.lock() {
            // A closed stdout must not take the service down.
            let _ = sink.write_all(line.as_bytes());
            let _ = sink.flush();
        }
    }

    pub fn debug(&self, msg: &str, fields: &[(&str, Value)]) {
        self.log(Level::Debug, msg, fields);
    }

    pub fn info(&self, msg: &str, fields: &[(&str, Value)]) {
        self.log(Level::Info, msg, fields);
    }

    pub fn warn(&self, msg: &str, fields: &[(&str, Value)]) {
        self.log(Level::Warn, msg, fields);
    }

    pub fn error(&self, msg: &str, fields: &[(&str, Value)]) {
        self.log(Level::Error, msg, fields);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    const T: fn() -> UtcTime = || UtcTime::new(1_794_909_600, 123_456_789);

    #[test]
    fn threshold_filters_on_each_dialects_scale() {
        let cap = Capture::default();
        let log = Logger::builder(Dialect::Slog, Level::Warn.slog_value())
            .sink(Box::new(cap.clone()))
            .clock(T)
            .build();
        log.debug("d", &[]);
        log.info("i", &[]);
        log.warn("w", &[]);
        log.error("e", &[]);
        assert_eq!(cap.text().lines().count(), 2);

        let cap = Capture::default();
        let log = Logger::builder(Dialect::Structlog, python_level_threshold("warning"))
            .sink(Box::new(cap.clone()))
            .clock(T)
            .build();
        log.info("i", &[]);
        log.warn("w", &[]);
        assert_eq!(cap.text().lines().count(), 1);
        assert!(cap.text().contains("\"level\": \"warning\""));
    }

    #[test]
    fn one_whole_line_per_event_ending_in_newline() {
        let cap = Capture::default();
        let log = Logger::builder(Dialect::Slog, 0)
            .sink(Box::new(cap.clone()))
            .clock(T)
            .build();
        log.info(
            "sweep done",
            &[("claimed", json!(3)), ("dry_run", json!(false))],
        );
        assert_eq!(
            cap.text(),
            "{\"time\":\"2026-11-17T10:00:00.123456789Z\",\"level\":\"INFO\",\"msg\":\"sweep done\",\"claimed\":3,\"dry_run\":false}\n"
        );
    }

    #[tokio::test]
    async fn structlog_picks_up_the_request_id_of_the_current_task() {
        let cap = Capture::default();
        let log = Logger::builder(Dialect::Structlog, 20)
            .sink(Box::new(cap.clone()))
            .clock(T)
            .build();
        log.info("outside", &[]);
        bliss_error::request_id::scope("rid-1".to_owned(), async {
            log.info("inside", &[("k", json!(1))])
        })
        .await;
        let text = cap.text();
        let mut lines = text.lines();
        assert_eq!(
            lines.next().unwrap(),
            "{\"event\": \"outside\", \"level\": \"info\", \"timestamp\": \"2026-11-17T10:00:00.123456Z\"}"
        );
        assert_eq!(
            lines.next().unwrap(),
            "{\"k\": 1, \"event\": \"inside\", \"request_id\": \"rid-1\", \"level\": \"info\", \"timestamp\": \"2026-11-17T10:00:00.123456Z\"}"
        );
    }

    #[test]
    fn python_level_names_match_the_real_logging_module() {
        let g: Value = serde_json::from_str(
            &std::fs::read_to_string(format!(
                "{}/tests/data/float_golden.json",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap(),
        )
        .unwrap();
        let mut n = 0;
        for (name, want) in g["levels"].as_object().unwrap() {
            match want.as_i64() {
                Some(w) => assert_eq!(i64::from(python_level_threshold(name)), w, "{name:?}"),
                // BASIC_FORMAT is a str: Python would crash at startup, this falls back to INFO.
                None => assert_eq!(
                    (name.as_str(), python_level_threshold(name)),
                    ("BASIC_FORMAT", 20)
                ),
            }
            n += 1;
        }
        assert_eq!(n, 26);
    }

    #[test]
    fn python_level_names() {
        for (name, want) in [
            ("debug", 10),
            ("INFO", 20),
            ("Warning", 30),
            ("warn", 30),
            ("error", 40),
            ("critical", 50),
            ("fatal", 50),
            ("notset", 0),
            ("", 20),
            ("nonsense", 20),
            ("10", 20),
        ] {
            assert_eq!(python_level_threshold(name), want, "{name:?}");
        }
    }

    #[test]
    fn concurrent_writers_never_interleave_inside_a_line() {
        let cap = Capture::default();
        let log = Logger::builder(Dialect::Slog, 0)
            .sink(Box::new(cap.clone()))
            .clock(T)
            .build();
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let log = log.clone();
                std::thread::spawn(move || {
                    for i in 0..200 {
                        log.info(
                            "x",
                            &[
                                ("t", json!(t)),
                                ("i", json!(i)),
                                ("pad", json!("p".repeat(300))),
                            ],
                        );
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let text = cap.text();
        assert_eq!(text.lines().count(), 1600);
        for l in text.lines() {
            let v: Value = serde_json::from_str(l).expect("every line is whole, valid JSON");
            assert_eq!(v["msg"], "x");
        }
    }
}
