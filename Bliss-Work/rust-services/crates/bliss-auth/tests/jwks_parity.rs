//! The Rust `JwksCache` against the REAL Python `jwks_auth.JwksCache` (httpx, resilience breaker
//! and retry) over scripted scenarios with a frozen clock: cold start, TTL boundary, the
//! kid-miss cooldown, breaker open / half-open / closed, a non-transient 4xx, concurrent callers,
//! document replacement and an empty document. `data/jwks_golden.json` is regenerated with
//! `gen_jwks_golden.sh`. Same step times, same stub, same expected result and fetch count.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bliss_auth::jwks::{JwksCache, JwksConfig, JwksFetcher, KeyError};
use bliss_auth::resilience::AttemptError;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};

fn pubkey(kid: &str) -> [u8; 32] {
    let seed = ring::digest::digest(&ring::digest::SHA256, kid.as_bytes());
    let pair = Ed25519KeyPair::from_seed_unchecked(seed.as_ref()).unwrap();
    pair.public_key().as_ref().try_into().unwrap()
}

fn okp(kid: &str) -> Value {
    json!({"kty": "OKP", "crv": "Ed25519", "kid": kid, "x": URL_SAFE_NO_PAD.encode(pubkey(kid))})
}

fn doc(variant: &str) -> Value {
    match variant {
        "A" => {
            json!({"keys": [okp("k1"), okp("k2"), {"kty": "RSA", "kid": "rsa"}, {"kty": "OKP", "crv": "X25519", "kid": "xk", "x": URL_SAFE_NO_PAD.encode(pubkey("k1"))}, {"kty": "OKP", "crv": "Ed25519", "x": URL_SAFE_NO_PAD.encode(pubkey("k1"))}]})
        }
        "B" => json!({"keys": [okp("k3")]}),
        "C" => json!({"keys": [okp("k1")]}),
        "D" => json!({"keys": []}),
        other => panic!("{other}"),
    }
}

/// (mode, document variant, fetch count, request ids seen)
type StubState = (String, String, u32, Vec<Option<String>>);

#[derive(Clone)]
struct Stub {
    state: Arc<Mutex<StubState>>,
}

impl JwksFetcher for Stub {
    async fn fetch(&self, request_id: Option<&str>) -> Result<Value, AttemptError> {
        let (mode, variant) = {
            let mut s = self.state.lock().unwrap();
            s.2 += 1;
            s.3.push(request_id.map(str::to_owned));
            (s.0.clone(), s.1.clone())
        };
        match mode.as_str() {
            "ok" => Ok(doc(&variant)),
            code if code.starts_with('5') => Err(AttemptError {
                message: format!("HTTP {code}"),
                transient: true,
            }),
            code => Err(AttemptError {
                message: format!("HTTP {code}"),
                transient: false,
            }),
        }
    }
}

fn label(key: [u8; 32]) -> String {
    ["k1", "k2", "k3"]
        .iter()
        .find(|k| pubkey(k) == key)
        .map_or_else(|| "key:?".to_owned(), |k| format!("key:{k}"))
}

async fn one(cache: &JwksCache<Stub>, kid: &Value) -> String {
    let kid = (!kid.is_null()).then_some(kid);
    match cache.get_key(kid, Some("rid-1")).await {
        Ok(Some(k)) => label(k),
        Ok(None) => "none".to_owned(),
        Err(KeyError::CircuitOpen(_)) => "circuit_open".to_owned(),
        Err(KeyError::Fetch(_)) => "http_error".to_owned(),
    }
}

#[tokio::test(start_paused = true)]
async fn every_scenario_matches_the_real_python_cache() {
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{}/tests/data/jwks_golden.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap();
    let scenarios = golden.as_array().unwrap();
    assert_eq!(scenarios.len(), 12);
    let mut steps_checked = 0;
    for scenario in scenarios {
        let name = scenario["name"].as_str().unwrap();
        let now = Arc::new(Mutex::new(0.0_f64));
        let stub = Stub {
            state: Arc::new(Mutex::new(("ok".into(), "A".into(), 0, Vec::new()))),
        };
        let clock = Arc::clone(&now);
        let cfg = JwksConfig {
            clock: Arc::new(move || *clock.lock().unwrap()),
            jitter: Arc::new(|c| c),
            ..JwksConfig::default()
        };
        let cache = Arc::new(JwksCache::new(stub.clone(), cfg));
        for step in scenario["steps"].as_array().unwrap() {
            *now.lock().unwrap() = step["t"].as_f64().unwrap();
            {
                let mut s = stub.state.lock().unwrap();
                s.0 = step["mode"].as_str().unwrap().to_owned();
                s.1 = step["doc"].as_str().unwrap().to_owned();
            }
            let n = step["n"].as_u64().unwrap();
            let kid = step["kid"].clone();
            let got: Value = if n > 1 {
                let mut set = tokio::task::JoinSet::new();
                for _ in 0..n {
                    let (cache, kid) = (Arc::clone(&cache), kid.clone());
                    set.spawn(async move { one(&cache, &kid).await });
                }
                let mut results = std::collections::BTreeSet::new();
                while let Some(r) = set.join_next().await {
                    results.insert(r.unwrap());
                }
                json!(results.into_iter().collect::<Vec<_>>())
            } else {
                json!(one(&cache, &kid).await)
            };
            assert_eq!(
                got, step["results"],
                "{name} t={} kid={}",
                step["t"], step["kid"]
            );
            assert_eq!(
                u64::from(stub.state.lock().unwrap().2),
                step["fetches"].as_u64().unwrap(),
                "{name} t={} kid={}: fetch count",
                step["t"],
                step["kid"]
            );
            steps_checked += 1;
        }
        // The caller's request id is forwarded to every fetch.
        assert!(
            stub.state
                .lock()
                .unwrap()
                .3
                .iter()
                .all(|r| r.as_deref() == Some("rid-1")),
            "{name}"
        );
    }
    assert!(steps_checked >= 40, "{steps_checked}");
}
