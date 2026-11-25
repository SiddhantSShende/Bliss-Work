//! The parsers against what the REAL legacy code does with the same strings.
//!
//! * `data/pydantic_matrix.json`: produced by `gen_pydantic_matrix.py` inside the legacy
//!   `sticky-svc` image (pydantic-settings 2.7.1, pydantic 2.10.4): explicit cases, an exhaustive
//!   enumeration of every string up to length 5 over `10_.e+-` (19,607 strings, int and float),
//!   name matching, and the real production validator's messages.
//! * `data/go_matrix.json`: produced by `gen_go_matrix.py` by running the REAL Go `sticky-relay`
//!   binary under 85 environment values and reading what it logged.
//!
//! Regenerate with the scripts next to the data (they run the legacy images, network-less).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::time::Duration;

use bliss_config::{Env, go, py};
use serde_json::Value;

fn load(name: &str) -> Value {
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")))
        .unwrap()
}

/// Python's repr of a float, or the `{"inf": ±1}` / `{"nan": true}` markers.
fn float_matches(want: &Value, got: f64) -> bool {
    if let Some(obj) = want.as_object() {
        return match (obj.get("inf").and_then(Value::as_i64), obj.get("nan")) {
            (Some(1), _) => got == f64::INFINITY,
            (Some(-1), _) => got == f64::NEG_INFINITY,
            (_, Some(_)) => got.is_nan(),
            _ => false,
        };
    }
    let expected: f64 = want.as_str().unwrap().parse().unwrap();
    expected.to_bits() == got.to_bits()
}

fn all_strings(alphabet: &str, max_len: usize) -> Vec<String> {
    let chars: Vec<char> = alphabet.chars().collect();
    let mut out = Vec::new();
    let mut layer = vec![String::new()];
    for _ in 0..max_len {
        let mut next = Vec::with_capacity(layer.len() * chars.len());
        for prefix in &layer {
            for c in &chars {
                let mut s = prefix.clone();
                s.push(*c);
                next.push(s);
            }
        }
        out.extend(next.iter().cloned());
        layer = next;
    }
    out
}

#[test]
fn matrix_was_produced_by_the_expected_library_versions() {
    let m = load("pydantic_matrix.json");
    assert_eq!(m["pydantic_settings"], "2.7.1");
    assert_eq!(m["pydantic"], "2.10.4");
}

#[test]
fn int_explicit_cases_match_pydantic() {
    let m = load("pydantic_matrix.json");
    let (mut checked, mut pinned_big) = (0, 0);
    for case in m["int"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        let got = py::parse_int(input);
        if case["ok"].as_bool().unwrap() {
            // Pinned difference: pydantic has arbitrary-size ints; this is an i64.
            let want = case["value"].as_number().unwrap().to_string();
            match want.parse::<i64>() {
                Ok(w) => assert_eq!(got, Some(w), "int {input:?}"),
                Err(_) => {
                    assert_eq!(got, None, "int {input:?} (beyond i64, refused on purpose)");
                    pinned_big += 1;
                }
            }
        } else {
            assert_eq!(got, None, "int {input:?} must be rejected like pydantic");
        }
        checked += 1;
    }
    assert_eq!(checked, 58);
    assert_eq!(
        pinned_big, 2,
        "9223372036854775808 and 99999999999999999999"
    );
}

#[test]
fn int_exhaustive_enumeration_matches_pydantic_except_the_pinned_quirk() {
    let m = load("pydantic_matrix.json");
    let fuzz = &m["fuzz"];
    let accepted: BTreeMap<String, i64> = fuzz["int"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_i64().unwrap()))
        .collect();
    let strings = all_strings(
        fuzz["alphabet"].as_str().unwrap(),
        fuzz["max_len"].as_u64().unwrap() as usize,
    );
    assert_eq!(strings.len() as u64, fuzz["total"].as_u64().unwrap());

    let mut pydantic_only = Vec::new();
    for s in &strings {
        let got = py::parse_int(s);
        match (accepted.get(s), got) {
            (Some(w), Some(g)) => assert_eq!(*w, g, "{s:?}"),
            (None, None) => {}
            (None, Some(g)) => panic!("{s:?}: Rust accepts {g} but pydantic rejects it"),
            (Some(_), None) => pydantic_only.push(s.clone()),
        }
    }
    // The pinned quirk: pydantic strips leading zeros before parsing the rest, so `0-1` is -1 and
    // `0__1` is 1. Refusing these is deliberate (a typo should stop startup, not become another
    // number). Exactly 60 strings, every one starting with 0 (after an optional sign) and
    // containing a second sign or a doubled underscore.
    assert_eq!(pydantic_only.len(), 60, "{pydantic_only:?}");
    for s in &pydantic_only {
        let body = s.trim_start_matches(['+', '-']);
        assert!(body.starts_with('0'), "{s:?}");
        assert!(
            body.contains('-') || s.contains("__") || body.contains('_'),
            "{s:?}"
        );
    }
}

#[test]
fn float_explicit_cases_match_pydantic() {
    let m = load("pydantic_matrix.json");
    let cases = m["float"].as_array().unwrap();
    assert_eq!(cases.len(), 68);
    for case in cases {
        let input = case["input"].as_str().unwrap();
        let got = py::parse_float(input);
        if case["ok"].as_bool().unwrap() {
            let g = got.unwrap_or_else(|| panic!("float {input:?} must be accepted"));
            assert!(
                float_matches(&case["value"], g),
                "float {input:?}: want {} got {g:?}",
                case["value"]
            );
        } else {
            assert_eq!(got, None, "float {input:?} must be rejected like pydantic");
        }
    }
}

#[test]
fn float_exhaustive_enumeration_matches_pydantic_exactly() {
    let m = load("pydantic_matrix.json");
    let fuzz = &m["fuzz"];
    let accepted = fuzz["float"].as_object().unwrap();
    let strings = all_strings(
        fuzz["alphabet"].as_str().unwrap(),
        fuzz["max_len"].as_u64().unwrap() as usize,
    );
    let mut n_accepted = 0;
    for s in &strings {
        match (accepted.get(s), py::parse_float(s)) {
            (Some(want), Some(g)) => {
                assert!(float_matches(want, g), "{s:?}: want {want} got {g:?}");
                n_accepted += 1;
            }
            (None, None) => {}
            (Some(w), None) => panic!("{s:?}: pydantic accepts ({w}) but Rust rejects"),
            (None, Some(g)) => panic!("{s:?}: Rust accepts {g} but pydantic rejects"),
        }
    }
    assert_eq!(n_accepted, accepted.len());
    assert_eq!(n_accepted, 1106);
}

#[test]
fn bool_matches_pydantic() {
    let m = load("pydantic_matrix.json");
    let cases = m["bool"].as_array().unwrap();
    assert_eq!(cases.len(), 37);
    for case in cases {
        let input = case["input"].as_str().unwrap();
        let want = case["ok"]
            .as_bool()
            .unwrap()
            .then(|| case["value"].as_bool().unwrap());
        assert_eq!(py::parse_bool(input), want, "bool {input:?}");
    }
}

#[test]
fn str_is_taken_verbatim_including_empty_and_whitespace() {
    let m = load("pydantic_matrix.json");
    for case in m["str"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        let env = Env::from_pairs([("S", input)]);
        let r = py::Reader::new(&env);
        assert_eq!(
            r.string("s", "DEFAULT"),
            case["value"].as_str().unwrap(),
            "str {input:?}"
        );
    }
}

#[test]
fn unset_variables_use_defaults_and_names_match_case_insensitively() {
    let m = load("pydantic_matrix.json");
    let empty = Env::default();
    let mut r = py::Reader::new(&empty);
    assert_eq!(r.int("i", -999), m["unset"]["i"]["value"].as_i64().unwrap());
    assert!(float_matches(
        &m["unset"]["f"]["value"],
        r.float("f", -999.0)
    ));
    assert!(!r.boolean("b", false));
    assert_eq!(r.string("s", "DEFAULT"), "DEFAULT");
    assert!(r.finish().is_ok());

    // "i" and "I" both reach field `i`; "iI" is a different name and does not.
    for (name, want) in m["name_case"].as_object().unwrap() {
        let env = Env::from_pairs([(name.as_str(), "41")]);
        let mut r = py::Reader::new(&env);
        assert_eq!(
            r.int("i", -999),
            want.as_i64().unwrap(),
            "env name {name:?}"
        );
    }
}

#[test]
fn a_set_but_unparseable_value_fails_startup_naming_the_variable_not_the_value() {
    let env = Env::from_pairs([("STICKY_PORT", "not-a-number"), ("STICKY_FLAG", "")]);
    let mut r = py::Reader::new(&env);
    assert_eq!(r.int("sticky_port", 8008), 8008);
    assert!(!r.boolean("sticky_flag", false));
    let err = r.finish().unwrap_err();
    assert_eq!(
        err.problems(),
        [
            "STICKY_PORT is not a valid integer",
            "STICKY_FLAG is not a valid boolean"
        ]
    );
    assert!(
        !err.to_string().contains("not-a-number"),
        "values must never be echoed"
    );
}

#[test]
fn production_refusal_matches_the_real_sticky_svc_validator() {
    let m = load("pydantic_matrix.json");
    for case in m["production"].as_array().unwrap() {
        let env_map = case["env"].as_object().unwrap();
        let tb_env = env_map.get("TB_ENV").and_then(Value::as_str).unwrap_or("");
        // The two checks the Python validator applies (the per-service wording of each problem
        // belongs to the service; the header, indentation and trigger are the shared part).
        let mut problems = Vec::new();
        let db = env_map
            .get("STICKY_DATABASE_URL")
            .and_then(Value::as_str)
            .unwrap_or("postgresql://taskboard:taskboard_dev_pw@localhost/x");
        if db.contains("taskboard_dev_pw") {
            problems.push("STICKY_DATABASE_URL still uses the dev password".to_owned());
        }
        if !db.contains("sslmode=verify-full") {
            problems
                .push("STICKY_DATABASE_URL must use sslmode=verify-full in production".to_owned());
        }
        if env_map
            .get("STICKY_INTERNAL_TOKEN")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
        {
            problems.push("STICKY_INTERNAL_TOKEN must be set in production".to_owned());
        }
        let got = py::refuse_insecure_in_production(tb_env, problems);
        if case["ok"].as_bool().unwrap() {
            assert!(got.is_ok(), "{env_map:?}");
        } else {
            assert_eq!(
                got.unwrap_err().to_string(),
                case["message"].as_str().unwrap(),
                "{env_map:?}"
            );
        }
    }
}

#[test]
fn go_sticky_relay_config_matrix() {
    let cases = load("go_matrix.json");
    let cases = cases.as_array().unwrap();
    assert_eq!(cases.len(), 85);
    for case in cases {
        let var = case["var"].as_str().unwrap();
        let input = case["input"].as_str().unwrap();
        if var == "LOG_LEVEL" && !case["started"].as_bool().unwrap() {
            // The start line is logged at INFO; a level above INFO hides it, so there are no values
            // to compare (`go_log_level_visibility_matches_the_real_binary` covers those cases).
            continue;
        }
        assert!(
            case["started"].as_bool().unwrap(),
            "{var}={input:?}: the real binary must start"
        );
        let env = if var == "__defaults__" {
            Env::default()
        } else {
            Env::from_pairs([(var, input)])
        };

        // The exact reads of services/sticky-relay/internal/config/config.go.
        let mut l = go::Lenient::new(&env);
        let sweep = l.seconds("SWEEP_INTERVAL_S", Duration::from_secs(60));
        let stale = l.seconds("STALE_AFTER_S", Duration::from_secs(300));
        let batch = l.positive_int("SWEEP_BATCH_LIMIT", 100).min(500);
        let dry = l.flag_true("DRY_RUN");

        // Pinned difference (written reason on `Lenient::seconds`): Go wraps beyond 9,223,372,036 s.
        // The matrix has no such value, so there is nothing to carve out here.
        assert_eq!(
            go::format_duration(sweep),
            case["sweep_interval"].as_str().unwrap(),
            "{var}={input:?}"
        );
        assert_eq!(
            go::format_duration(stale),
            case["stale_after"].as_str().unwrap(),
            "{var}={input:?}"
        );
        assert_eq!(
            batch,
            case["batch_limit"].as_i64().unwrap(),
            "{var}={input:?}"
        );
        assert_eq!(dry, case["dry_run"].as_bool().unwrap(), "{var}={input:?}");
    }
}

/// LOG_LEVEL: the real relay logs `sticky_relay_started` at INFO, so whether that line appears
/// reveals whether the level parsed to something above INFO. Go's `UnmarshalText` failing falls
/// back to INFO (line present).
#[test]
fn go_log_level_visibility_matches_the_real_binary() {
    let cases = load("go_matrix.json");
    let mut n = 0;
    for case in cases
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["var"] == "LOG_LEVEL")
    {
        let input = case["input"].as_str().unwrap();
        let level = if input.is_empty() {
            Some(0)
        } else {
            go::slog_level(input)
        }
        .unwrap_or(0);
        let info_line_visible = level <= 0; // INFO is 0
        // `started: false` means the start line never appeared in the container's output.
        assert_eq!(
            info_line_visible,
            case["started"].as_bool().unwrap(),
            "LOG_LEVEL={input:?}"
        );
        n += 1;
    }
    assert_eq!(n, 16);
}
