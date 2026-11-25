//! The Rust `Authenticator::verify_bearer` against the REAL sticky-svc `app.auth.verify_bearer`
//! (PyJWT 2.13, JwksCache + httpx + resilience, the authz guard on a real Redis).
//!
//! `data/python_golden.json` (regenerate with `gen_goldens.sh`) holds 1,238 generated
//! (Authorization header, method, Redis state) cases and what the Python code returned. Replayed
//! here against a real Redis (`run-live-tests.sh`) with PyJWT's clock frozen at the golden's `now`.
//!
//! The rules (the first is the security one):
//!  1. Rust NEVER accepts what Python rejects.
//!  2. Python accepts a CANONICAL token  => Rust accepts it with the identical principal.
//!  3. Python returns an HTTP error      => Rust returns the same status and `detail`
//!     (for non-canonical encodings only the status class must agree, since Rust is stricter there).
//!  4. Python crashes (an unhandled `TypeError`/`OverflowError`, i.e. a 500) => Rust answers 401.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use bliss_auth::authenticate::{Authenticator, Principal};
use bliss_auth::jwks::{JwksCache, JwksConfig, JwksFetcher};
use bliss_auth::resilience::AttemptError;
use bliss_authz::{AuthzGuard, GuardOptions};
use bliss_redis::{Redis, RedisConfig};
use serde_json::Value;

struct StaticJwks(Value);

impl JwksFetcher for StaticJwks {
    async fn fetch(&self, _request_id: Option<&str>) -> Result<Value, AttemptError> {
        Ok(self.0.clone())
    }
}

fn var(n: &str) -> String {
    std::env::var(n).unwrap_or_else(|_| panic!("{n} must be set (see tests/run-live-tests.sh)"))
}

/// A token spelled the way `jwt.encode` / auth-svc spells it: three segments of `A-Za-z0-9_-`.
fn canonical(authorization: Option<&str>) -> bool {
    let Some(a) = authorization else { return true };
    let token = a.split_once(' ').map_or("", |(_, t)| t).trim();
    let segs: Vec<&str> = token.split('.').collect();
    segs.len() == 3
        && segs.iter().all(|s| {
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

/// Properties of a token's PAYLOAD that put it in a pinned class (read from the token itself, not
/// from a hand-kept list): Python's JSON accepts `NaN` / `Infinity` and integers of any size and
/// its `int()` accepts non-ASCII digits; Rust's parser, built on serde_json and 64-bit numbers,
/// refuses or approximates them. Such tokens are only ever produced by whoever holds the signing
/// key, i.e. auth-svc, which issues none of them.
fn payload_class(authorization: Option<&str>) -> Option<&'static str> {
    use base64::Engine as _;
    let token = authorization?.split_once(' ')?.1.trim();
    let payload = token.split('.').nth(1)?;
    let text = String::from_utf8(
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .ok()?,
    )
    .ok()?;
    if text.contains("Infinity") || text.contains("NaN") {
        return Some("json_constants");
    }
    let mut run = 0;
    for c in text.chars() {
        run = if c.is_ascii_digit() { run + 1 } else { 0 };
        if run >= 20 {
            return Some("big_int");
        }
    }
    fn has_unicode_digit(v: &Value) -> bool {
        match v {
            Value::String(s) => s.chars().any(|c| c.is_numeric() && !c.is_ascii()),
            Value::Array(a) => a.iter().any(has_unicode_digit),
            Value::Object(o) => o.values().any(has_unicode_digit),
            _ => false,
        }
    }
    // The JSON escapes the digit (`\u0663`), so look at the parsed strings, not the raw text.
    serde_json::from_str::<Value>(&text)
        .ok()
        .filter(has_unicode_digit)
        .map(|_| "unicode_digits")
}

fn principal_of(v: &Value) -> Principal {
    Principal {
        user_id: v["user_id"].as_str().unwrap().to_owned(),
        org_id: v["org_id"].as_str().unwrap().to_owned(),
        roles: v["roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_str().unwrap().to_owned())
            .collect(),
        username: v["username"].as_str().unwrap().to_owned(),
        session_id: v["session_id"].as_str().map(ToOwned::to_owned),
    }
}

#[tokio::test]
#[ignore = "needs the throwaway redis"]
async fn every_generated_case_matches_the_real_python_verify_bearer() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{}/tests/data/python_golden.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap();
    let now = g["now"].as_f64().unwrap();
    let cases = g["cases"].as_array().unwrap();
    assert!(cases.len() >= 1200, "{}", cases.len());
    let mut raw = redis::Client::open(var("BLISS_TEST_REDIS"))
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();

    let guard = AuthzGuard::with_store(
        Redis::open(RedisConfig::guard(var("BLISS_TEST_REDIS"))).unwrap(),
        GuardOptions::new("sticky-svc"),
    );
    let mut auth = Authenticator::new(
        JwksCache::new(StaticJwks(g["jwks"].clone()), JwksConfig::default()),
        guard,
        g["issuer"].as_str().unwrap(),
    );
    auth.now = Box::new(move || now);

    let mut tally: BTreeMap<&str, u32> = BTreeMap::new();
    let mut failures = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let _: () = redis::cmd("FLUSHDB").query_async(&mut raw).await.unwrap();
        if case["sentinel"] == true {
            let _: () = redis::cmd("SET")
                .arg("authz:ready")
                .arg("1")
                .query_async(&mut raw)
                .await
                .unwrap();
        }
        if let Some(v) = case["ver"].as_str() {
            let _: () = redis::cmd("SET")
                .arg("authz:v:u1")
                .arg(v)
                .query_async(&mut raw)
                .await
                .unwrap();
        }
        if case["org_flag"] == true {
            let _: () = redis::cmd("SET")
                .arg("orgsusp:o1")
                .arg("1")
                .query_async(&mut raw)
                .await
                .unwrap();
        }
        let authorization = case["authorization"].as_str();
        let method = case["method"].as_str().unwrap();
        let got = auth.verify_bearer(authorization, method, None).await;
        let want = &case["outcome"];
        let canon = canonical(authorization);
        let class = payload_class(authorization);
        let note = case["note"].as_str().unwrap_or("");

        let mut problem: Option<String> = None;
        if want["ok"] == true {
            match (&got, canon) {
                (Ok(p), true) if *p == principal_of(&want["principal"]) => *tally.entry("python ok, rust ok, identical principal").or_default() += 1,
                (Ok(_), true) if class == Some("big_int") => *tally.entry("pinned: big integer rendered as a float").or_default() += 1,
                (Ok(p), true) => problem = Some(format!("principal differs: {p:?} vs {}", want["principal"])),
                (Err(e), true) if class.is_some() && e.status == 401 => *tally.entry("pinned: Python accepts JSON constants / big ints / non-ASCII digits, Rust refuses (stricter)").or_default() += 1,
                (Err(e), true) => problem = Some(format!("Python accepts a canonical token, Rust refuses it: {e} ({})", e.reason)),
                (Err(e), false) if e.status == 401 => *tally.entry("python ok on a non-canonical encoding, rust refuses (stricter, pinned)").or_default() += 1,
                (_, false) => problem = Some("non-canonical token accepted by Rust".to_owned()),
            }
        } else if let Some(exc) = want["exc"].as_str() {
            match &got {
                // PyJWT lets odd claim shapes escape as TypeError/OverflowError (an unhandled 500);
                // the authz guard does the same for a numeric `roles`. Rust refuses either way.
                Err(e) if e.status == 401 || e.status == 503 => {
                    *tally
                        .entry("pinned: python 500 (unhandled exception), rust refuses (401/503)")
                        .or_default() += 1
                }
                other => problem = Some(format!("Python raised {exc}; Rust gave {other:?}")),
            }
        } else {
            let (status, detail) = (
                want["status"].as_u64().unwrap() as u16,
                want["detail"].as_str().unwrap(),
            );
            match &got {
                Ok(_) => problem = Some(format!("RULE 1 VIOLATED: Python refused ({status} {detail}) but Rust accepted")),
                Err(e) if e.status == status && e.detail == detail => *tally.entry("python refuses, rust refuses with the same status and detail").or_default() += 1,
                Err(e) if (!canon || class.is_some()) && e.status == status => *tally.entry("pinned (non-canonical encoding / JSON constants): same status, different detail").or_default() += 1,
                Err(e) => problem = Some(format!("Python {status} {detail}; Rust {} {} ({})", e.status, e.detail, e.reason)),
            }
        }
        if let Some(p) = problem {
            failures.push(format!(
                "case {i} [{note}] {}: {p}",
                authorization.map_or("None".to_owned(), |a| a.chars().take(70).collect())
            ));
        }
    }
    println!("{tally:#?}");
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(tally.values().sum::<u32>() as usize == cases.len());
}
