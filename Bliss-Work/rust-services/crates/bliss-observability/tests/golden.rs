//! Both dialects against the REAL implementations: Go 1.26 `log/slog` JSONHandler and the legacy
//! images' structlog pipeline, over the same 35 cases (control characters, DEL, U+2028, astral
//! characters, 64-bit integers, float edge cases, nested values, key collisions, nanosecond
//! boundaries, request-id context). Regenerate with `tests/gen_log_goldens.sh`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use bliss_observability::log::{Level, render_slog, render_structlog};
use bliss_observability::time::UtcTime;
use serde_json::Value;

fn golden() -> Value {
    let path = format!("{}/tests/data/log_golden.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn level(s: &str) -> Level {
    match s {
        "debug" => Level::Debug,
        "info" => Level::Info,
        "warn" => Level::Warn,
        "error" => Level::Error,
        "critical" => Level::Critical,
        other => panic!("level {other}"),
    }
}

struct Case {
    name: String,
    time: UtcTime,
    level: Level,
    msg: String,
    fields: Vec<(String, Value)>,
    context: Vec<(String, Value)>,
}

fn cases(g: &Value) -> Vec<Case> {
    g["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| Case {
            name: c["name"].as_str().unwrap().to_owned(),
            time: UtcTime::new(
                c["secs"].as_i64().unwrap(),
                c["nanos"].as_u64().unwrap() as u32,
            ),
            level: level(c["level"].as_str().unwrap()),
            msg: c["msg"].as_str().unwrap().to_owned(),
            fields: c["fields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| (f[0].as_str().unwrap().to_owned(), f[1].clone()))
                .collect(),
            context: c["context"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        })
        .collect()
}

fn refs(v: &[(String, Value)]) -> Vec<(&str, Value)> {
    v.iter().map(|(k, v)| (k.as_str(), v.clone())).collect()
}

#[test]
fn goldens_come_from_the_expected_versions() {
    let g = golden();
    assert_eq!(g["go"], "go version go1.26.11 linux/amd64");
    assert_eq!(g["structlog"], "24.4.0");
}

#[test]
fn slog_dialect_is_byte_identical_to_the_real_handler() {
    let g = golden();
    let mut n = 0;
    for c in cases(&g) {
        let want = g["slog"][&c.name]
            .as_str()
            .unwrap_or_else(|| panic!("no slog golden for {}", c.name));
        assert_eq!(
            render_slog(c.time, c.level, &c.msg, &refs(&c.fields)),
            want,
            "case {}",
            c.name
        );
        n += 1;
    }
    assert_eq!(n, 35);
}

#[test]
fn structlog_dialect_is_byte_identical_to_the_real_pipeline() {
    let g = golden();
    let (mut compared, mut skipped) = (0, 0);
    for c in cases(&g) {
        match g["structlog_lines"][&c.name].as_str() {
            // A keyword argument named `event` is a TypeError in Python: not a call that exists.
            None => {
                assert!(
                    c.fields.iter().any(|(k, _)| k == "event"),
                    "{} was skipped without reason",
                    c.name
                );
                skipped += 1;
            }
            Some(want) => {
                assert_eq!(
                    render_structlog(c.time, c.level, &c.msg, &refs(&c.fields), &refs(&c.context)),
                    want,
                    "case {}",
                    c.name
                );
                compared += 1;
            }
        }
    }
    assert_eq!((compared, skipped), (34, 1));
}

#[test]
fn the_cases_exercise_what_they_claim_to() {
    // Guard against a generator that silently stops producing the hard cases.
    let g = golden();
    let slog = g["slog"].as_object().unwrap();
    let all = slog
        .values()
        .map(|v| v.as_str().unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    for needle in [
        "\\u0008",
        "\\u2028",
        "ERROR+4",
        "5e-324",
        "1e+21",
        "1e-7",
        "18446744073709551615",
        "\"time\":\"2026-11-17T10:00:00Z\"",
    ] {
        assert!(all.contains(needle), "slog goldens never contain {needle}");
    }
    let py = g["structlog_lines"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    for needle in [
        "\\ud83d\\ude00",
        "\\u007f",
        "1e+21",
        "1e-07",
        "-0.0",
        "1000000000000000.0",
        "\"request_id\": \"abc123\"",
    ] {
        assert!(
            py.contains(needle),
            "structlog goldens never contain {needle}"
        );
    }
}
