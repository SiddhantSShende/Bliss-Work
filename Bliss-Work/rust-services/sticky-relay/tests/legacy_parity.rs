//! The Rust relay against what the REAL legacy Go packages did over the same inputs
//! (`tests/gen_relay_goldens.sh` builds the legacy module in a throwaway container and runs
//! `sweep.Plan`, `emit.Messages`, `pins.Client`, segmentio/kafka-go's `Hash` balancer and
//! `time.Parse(time.RFC3339)` over the corpus in `gen_relay_cases.py`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bliss_kafka::partitioner::hash_partition;
use bliss_observability::time::UtcTime;
use bytes::Bytes;
use http_body_util::Full;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use sticky_relay::emit::{EVENT_TYPE, TOPIC, build_event, messages};
use sticky_relay::gotime::parses_as_rfc3339;
use sticky_relay::pins::Client;
use sticky_relay::sweep::{MAX_NUDGES, Pin, Refresh, plan};
use tokio::net::TcpListener;

fn golden() -> Value {
    let path = format!(
        "{}/tests/data/relay_golden.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn golden_comes_from_the_expected_legacy_code() {
    let g = golden();
    assert_eq!(g["go"], "go version go1.26.11 linux/amd64");
    assert_eq!(g["kafka_go"], "github.com/segmentio/kafka-go v0.4.48");
    assert_eq!(
        (
            g["topic"].as_str().unwrap(),
            g["event_type"].as_str().unwrap(),
            g["max_nudges"].as_i64().unwrap()
        ),
        (TOPIC, EVENT_TYPE, MAX_NUDGES)
    );
}

#[test]
fn plan_matches_the_real_go_planner_on_313_pages() {
    let g = golden();
    let inputs = g["cases"]["plan"].as_array().unwrap();
    let outputs = g["plan"].as_array().unwrap();
    assert_eq!((inputs.len(), outputs.len()), (313, 313));
    for (input, output) in inputs.iter().zip(outputs) {
        assert_eq!(input["name"], output["name"]);
        let pins: Vec<Pin> = input["pins"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| Pin {
                task_id: p["taskId"].as_str().unwrap().into(),
                org_id: p["orgId"].as_str().unwrap().into(),
                assignee_id: p["assigneeId"].as_str().unwrap().into(),
                delivery_attempts: p["attempts"].as_i64().unwrap(),
            })
            .collect();
        let want: Vec<Refresh> = output["refreshes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| Refresh {
                org_id: r["orgId"].as_str().unwrap().into(),
                assignee_id: r["assigneeId"].as_str().unwrap().into(),
                pin_count: r["pinCount"].as_i64().unwrap(),
            })
            .collect();
        assert_eq!(plan(&pins), want, "case {}", input["name"]);
    }
}

/// `2026-11-17T10:00:00.123456789Z` -> instant (the corpus only uses UTC `Z` times).
fn parse_utc(s: &str) -> UtcTime {
    let (date, time) = s.trim_end_matches('Z').split_once('T').unwrap();
    let d: Vec<i64> = date.split('-').map(|x| x.parse().unwrap()).collect();
    let (hms, frac) = time.split_once('.').map_or((time, ""), |(a, b)| (a, b));
    let t: Vec<i64> = hms.split(':').map(|x| x.parse().unwrap()).collect();
    // days from civil (Hinnant)
    let (y, m, day) = (d[0] - i64::from(d[1] <= 2), d[1], d[2]);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let nanos: u32 = format!("{frac:0<9}")[..9].parse().unwrap();
    UtcTime::new(days * 86_400 + t[0] * 3600 + t[1] * 60 + t[2], nanos)
}

fn is_uuid_v4(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && [8, 13, 18, 23].iter().all(|&i| b[i] == b'-')
        && b.iter()
            .enumerate()
            .all(|(i, c)| [8, 13, 18, 23].contains(&i) || matches!(c, b'0'..=b'9' | b'a'..=b'f'))
        && b[14] == b'4'
        && matches!(b[19], b'8' | b'9' | b'a' | b'b')
}

#[test]
fn event_json_is_byte_identical_to_the_real_go_marshaller() {
    let g = golden();
    let (inputs, outputs) = (
        g["cases"]["emit"].as_array().unwrap(),
        g["emit"].as_array().unwrap(),
    );
    assert_eq!(inputs.len(), 9);
    let mut events = 0;
    for (input, output) in inputs.iter().zip(outputs) {
        let now = parse_utc(input["now"].as_str().unwrap());
        let refreshes: Vec<Refresh> = input["refreshes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| Refresh {
                org_id: r["orgId"].as_str().unwrap().into(),
                assignee_id: r["assigneeId"].as_str().unwrap().into(),
                pin_count: r["pinCount"].as_i64().unwrap(),
            })
            .collect();
        let msgs = messages(&refreshes, now);
        let want = output["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), want.len(), "{}", input["name"]);
        for (i, (m, w)) in msgs.iter().zip(want).enumerate() {
            assert_eq!(w["topic"], TOPIC);
            assert_eq!(
                m.key,
                w["key"].as_str().unwrap().as_bytes(),
                "{} key {i}",
                input["name"]
            );
            assert!(w["event_id_is_uuid4"].as_bool().unwrap());
            // Our value has a real random event id: swap it for the placeholder the golden uses.
            let value = String::from_utf8(m.value.clone()).unwrap();
            let id = value
                .split("\"eventId\":\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
                .to_owned();
            assert!(is_uuid_v4(&id), "event id {id}");
            assert_eq!(
                value.replacen(&id, "<EVENT_ID>", 1),
                w["value"].as_str().unwrap(),
                "{} event {i}",
                input["name"]
            );
            assert_eq!(build_event(&refreshes[i], now, &id), value);
            events += 1;
        }
    }
    assert!(events > 40);
}

#[test]
fn event_ids_are_unique() {
    let r = [Refresh {
        org_id: "o".into(),
        assignee_id: "a".into(),
        pin_count: 1,
    }];
    let ids: std::collections::HashSet<String> = (0..500)
        .map(|_| String::from_utf8(messages(&r, UtcTime::new(0, 0)).remove(0).value).unwrap())
        .collect();
    assert_eq!(ids.len(), 500);
}

#[test]
fn partitions_match_the_real_kafka_go_hash_balancer() {
    let g = golden();
    let counts: Vec<usize> = g["cases"]["partition_counts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_u64().unwrap() as usize)
        .collect();
    let table = g["partitions"].as_object().unwrap();
    assert!(table.len() >= 1600 && counts.len() == 21);
    let mut checked = 0;
    for (key, row) in table {
        for (n, want) in counts.iter().zip(row.as_array().unwrap()) {
            assert_eq!(
                i64::from(hash_partition(key.as_bytes(), *n)),
                want.as_i64().unwrap(),
                "key {key:?} over {n} partitions"
            );
            checked += 1;
        }
    }
    assert!(checked > 33_000, "{checked}");
}

#[test]
fn rfc3339_acceptance_matches_go_time_parse_on_1560_strings() {
    let g = golden();
    let (inputs, verdicts) = (
        g["cases"]["rfc3339"].as_array().unwrap(),
        g["rfc3339"].as_array().unwrap(),
    );
    assert_eq!((inputs.len(), verdicts.len()), (1560, 1560));
    let mut accepted = 0;
    for (s, v) in inputs.iter().zip(verdicts) {
        let (s, want) = (s.as_str().unwrap(), v.as_bool().unwrap());
        assert_eq!(parses_as_rfc3339(s), want, "{s:?}");
        accepted += usize::from(want);
    }
    assert_eq!(accepted, 111);
}

struct Seen {
    method: String,
    path: String,
    query: String,
    token: String,
}

/// A one-shot HTTP/1.1 server answering every request with a scripted status and body.
async fn scripted(status: u16, body: String) -> (String, Arc<Mutex<Option<Seen>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(None));
    let seen2 = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (seen, body) = (Arc::clone(&seen2), body.clone());
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<hyper::body::Incoming>| {
                    let (seen, body) = (Arc::clone(&seen), body.clone());
                    async move {
                        *seen.lock().unwrap() = Some(Seen {
                            method: req.method().to_string(),
                            path: req.uri().path().to_owned(),
                            query: req.uri().query().unwrap_or("").to_owned(),
                            token: req
                                .headers()
                                .get("x-internal-token")
                                .and_then(|v| v.to_str().ok())
                                .unwrap_or("")
                                .to_owned(),
                        });
                        let mut r = Response::new(Full::new(Bytes::from(body)));
                        *r.status_mut() = StatusCode::from_u16(status).unwrap();
                        r.headers_mut()
                            .insert("content-type", "application/json".parse().unwrap());
                        Ok::<_, Infallible>(r)
                    }
                });
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });
    (url, seen)
}

#[tokio::test]
async fn pins_client_matches_the_real_go_client_on_42_scripted_responses() {
    let g = golden();
    let (inputs, outputs) = (
        g["cases"]["http"].as_array().unwrap(),
        g["http"].as_array().unwrap(),
    );
    assert_eq!((inputs.len(), outputs.len()), (42, 42));
    let (mut ok_cases, mut err_cases) = (0, 0);
    for (input, want) in inputs.iter().zip(outputs) {
        let name = input["name"].as_str().unwrap();
        let (url, seen) = scripted(
            input["status"].as_u64().unwrap() as u16,
            input["body"].as_str().unwrap().to_owned(),
        )
        .await;
        let older = match (
            input.get("older_than_ns").and_then(Value::as_u64),
            input.get("older_than_s").and_then(Value::as_u64),
        ) {
            (Some(ns), _) => Duration::from_nanos(ns),
            (None, Some(s)) => Duration::from_secs(s),
            _ => Duration::from_secs(300),
        };
        let limit = input.get("limit").and_then(Value::as_i64).unwrap_or(100);
        let got = Client::new(&url, "tok-123").undelivered(older, limit).await;

        // The request the legacy client sent and the one this client sends.
        let s = seen.lock().unwrap().take().unwrap();
        let w = &want["request"];
        assert_eq!(
            (
                s.method.as_str(),
                s.path.as_str(),
                s.query.as_str(),
                s.token.as_str()
            ),
            (
                w["method"].as_str().unwrap(),
                w["path"].as_str().unwrap(),
                w["rawQuery"].as_str().unwrap(),
                w["token"].as_str().unwrap()
            ),
            "{name}: request"
        );

        match (got, want.get("error").and_then(Value::as_str)) {
            (Ok(pins), None) => {
                let want_pins = want["pins"].as_array().unwrap();
                assert_eq!(pins.len(), want_pins.len(), "{name}");
                for (p, w) in pins.iter().zip(want_pins) {
                    assert_eq!(
                        (
                            p.task_id.as_str(),
                            p.org_id.as_str(),
                            p.assignee_id.as_str(),
                            p.delivery_attempts
                        ),
                        (
                            w["taskId"].as_str().unwrap(),
                            w["orgId"].as_str().unwrap(),
                            w["assigneeId"].as_str().unwrap(),
                            w["deliveryAttempts"].as_i64().unwrap()
                        ),
                        "{name}"
                    );
                }
                ok_cases += 1;
            }
            (Err(e), Some(go_err)) => {
                if go_err.starts_with("sticky-svc returned") {
                    // Status errors (and the 512-byte snippet) are identical, byte for byte.
                    assert_eq!(e, go_err, "{name}");
                } else {
                    // Decode errors: same failure class and prefix; the inner JSON diagnostic is
                    // the library's own wording.
                    assert!(
                        go_err.starts_with("decode undelivered pins:")
                            && e.starts_with("decode undelivered pins:"),
                        "{name}: {e} vs {go_err}"
                    );
                }
                err_cases += 1;
            }
            (got, want_err) => panic!("{name}: Rust {got:?} but Go error {want_err:?}"),
        }
    }
    assert_eq!((ok_cases, err_cases), (22, 20));
}
