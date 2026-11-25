//! `SecurityConfig::from_env` against what the REAL legacy sticky-relay binary did with the same
//! environment (`tests/gen_kafkaauth_matrix.py` runs the real image, network-less, 179 cases):
//! accepted vs refused, and the exact refusal text.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use bliss_config::Env;
use bliss_kafka::security::SecurityConfig;
use serde_json::Value;

#[test]
fn security_config_agrees_with_the_legacy_binary_on_all_cases() {
    let dir = format!("{}/tests/data/ca", env!("CARGO_MANIFEST_DIR"));
    let matrix: Value = serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{}/tests/data/kafkaauth_matrix.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap();
    let cases = matrix.as_array().unwrap();
    assert_eq!(cases.len(), 179);
    let (mut started, mut refused) = (0, 0);
    for case in cases {
        // The legacy container saw the fixtures at /ca; here they live in the crate.
        let pairs: Vec<(String, String)> = case["env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().replace("/ca", &dir)))
            .collect();
        let result = SecurityConfig::from_env(&Env::from_pairs(pairs));
        let want_started = case["started"].as_bool().unwrap();
        match result {
            Ok(_) => {
                assert!(
                    want_started,
                    "{}: legacy refused ({}) but Rust accepted",
                    case["env"], case["error"]
                );
                started += 1;
            }
            Err(e) => {
                assert!(
                    !want_started,
                    "{}: legacy accepted but Rust refused: {e}",
                    case["env"]
                );
                // Compare with the fixture directory mapped back to the container path.
                assert_eq!(
                    e.to_string().replace(&dir, "/ca"),
                    case["error"].as_str().unwrap(),
                    "{}",
                    case["env"]
                );
                refused += 1;
            }
        }
    }
    assert_eq!((started, refused), (70, 109));
}

#[test]
fn the_fixture_ca_loads_and_builds_a_tls_config() {
    let dir = format!("{}/tests/data/ca", env!("CARGO_MANIFEST_DIR"));
    let env = Env::from_pairs([
        ("KAFKA_SECURITY_PROTOCOL", "SASL_SSL".to_owned()),
        ("KAFKA_SASL_USERNAME", "u".to_owned()),
        ("KAFKA_SASL_PASSWORD", "p".to_owned()),
        ("KAFKA_SSL_CA_LOCATION", format!("{dir}/valid.pem")),
    ]);
    let cfg = SecurityConfig::from_env(&env).unwrap();
    assert!(cfg.tls().is_some());
}
