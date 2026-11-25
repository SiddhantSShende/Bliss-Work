//! The Rust guard against the REAL Python `authz_version.AuthzGuard`.
//!
//! `data/python_golden.json` (regenerate with `gen_goldens.sh`) holds, for thousands of generated
//! (Redis state, claims, method, allow_admins, Redis up/down) cases, what the real Python guard
//! decided and which `authz_check_total` results it counted, plus deterministic fail-fast
//! sequences. The cases are replayed here against a REAL Redis (`run-live-tests.sh`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bliss_authz::{
    AuthzError, AuthzErrorKind, AuthzGuard, AuthzStore, FailFastPolicy, GuardOptions,
};
use bliss_redis::{Redis, RedisConfig};
use serde_json::{Map, Value};

fn golden() -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{}/tests/data/python_golden.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap()
}

fn var(n: &str) -> String {
    std::env::var(n).unwrap_or_else(|_| panic!("{n} must be set (see tests/run-live-tests.sh)"))
}

type Counts = Arc<Mutex<BTreeMap<String, u64>>>;

fn options(service: &str, allow_admins: bool, policy: FailFastPolicy) -> (GuardOptions, Counts) {
    let counts: Counts = Arc::default();
    let sink = Arc::clone(&counts);
    let mut o = GuardOptions::new(service);
    o.allow_admins = allow_admins;
    o.policy = policy;
    o.observer =
        Arc::new(move |r: &str| *sink.lock().unwrap().entry(r.to_owned()).or_default() += 1);
    (o, counts)
}

fn outcome_of(r: &Result<(), AuthzError>) -> Value {
    match r {
        Ok(()) => serde_json::json!({"ok": true}),
        Err(e) => {
            let cls = match e.kind {
                AuthzErrorKind::Stale => "StaleAuthorization",
                AuthzErrorKind::OrgSuspended => "OrgSuspended",
                AuthzErrorKind::Unavailable => "AuthzUnavailable",
            };
            serde_json::json!({"ok": false, "cls": cls, "status": e.status_code(), "code": e.code(), "reason": e.reason})
        }
    }
}

#[tokio::test]
#[ignore = "needs the throwaway redis"]
async fn every_generated_case_matches_the_real_python_guard() {
    let g = golden();
    let cases = g["cases"].as_array().unwrap();
    assert!(cases.len() >= 4800, "{}", cases.len());
    let mut raw = redis::Client::open(var("BLISS_TEST_REDIS"))
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let (mut compared, mut pinned_type_error, mut ok, mut denied) = (0, 0, 0, 0);

    for (i, case) in cases.iter().enumerate() {
        let up = case["redis"] == "up";
        if up {
            let _: () = redis::cmd("FLUSHDB").query_async(&mut raw).await.unwrap();
            for (k, v) in case["keys"].as_object().unwrap() {
                let _: () = redis::cmd("SET")
                    .arg(k)
                    .arg(v.as_str().unwrap())
                    .query_async(&mut raw)
                    .await
                    .unwrap();
            }
        }
        let url = var(if up {
            "BLISS_TEST_REDIS"
        } else {
            "BLISS_TEST_REDIS_DOWN"
        });
        let (opts, counts) = options(
            "svc",
            case["allow"].as_bool().unwrap(),
            FailFastPolicy::RearmOnReject,
        );
        let guard = AuthzGuard::with_store(Redis::open(RedisConfig::guard(url)).unwrap(), opts);
        let claims: Map<String, Value> = case["claims"].as_object().unwrap().clone();
        let method = case["method"].as_str().unwrap_or("");
        let got = guard.check(&claims, method).await;
        let want = &case["outcome"];

        if want["cls"] == "EXC:TypeError" {
            // Python raises TypeError for a roles claim that is a number (an unhandled 500). Rust
            // refuses it as unavailable (503), fail closed. Pinned difference; auth-svc only ever
            // issues a list.
            assert_eq!(
                outcome_of(&got),
                serde_json::json!({"ok": false, "cls": "AuthzUnavailable", "status": 503, "code": "authorization_unavailable", "reason": "invalid_roles"}),
                "case {i}: {case}"
            );
            pinned_type_error += 1;
            continue;
        }
        assert_eq!(&outcome_of(&got), want, "case {i}: {case}");
        let want_counts: BTreeMap<String, u64> = case["metrics"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_u64().unwrap()))
            .collect();
        assert_eq!(
            *counts.lock().unwrap(),
            want_counts,
            "case {i} metrics: {case}"
        );
        if want["ok"] == true {
            ok += 1
        } else {
            denied += 1
        }
        compared += 1;
    }
    assert!(
        compared > 4000 && pinned_type_error > 100 && ok > 1000 && denied > 1000,
        "{compared} {pinned_type_error} {ok} {denied}"
    );
}

/// A scripted store for the fail-fast sequences (the Python oracle used the same shape).
#[derive(Clone)]
struct Stub {
    down: Arc<Mutex<bool>>,
}

impl AuthzStore for Stub {
    async fn mget(&self, _keys: &[&str]) -> Result<Vec<Option<String>>, String> {
        if *self.down.lock().unwrap() {
            Err("down".to_owned())
        } else {
            Ok(vec![Some("1".into()), None, None])
        }
    }

    async fn get(&self, _key: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    async fn scan_match(&self, _pattern: &str, _count: usize) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

async fn run_sequence(seq: &Value, policy: FailFastPolicy) -> Vec<String> {
    let down = Arc::new(Mutex::new(false));
    let now = Arc::new(Mutex::new(0.0_f64));
    let (mut opts, _counts) = options("seq", false, policy);
    let clock = Arc::clone(&now);
    opts.clock = Arc::new(move || *clock.lock().unwrap());
    let guard = AuthzGuard::with_store(
        Stub {
            down: Arc::clone(&down),
        },
        opts,
    );
    let claims: Map<String, Value> = seq["claims"].as_object().unwrap().clone();
    let mut out = Vec::new();
    for step in seq["steps"].as_array().unwrap() {
        *now.lock().unwrap() = step["t"].as_f64().unwrap();
        *down.lock().unwrap() = step["redis"] == "down";
        out.push(
            match guard.check(&claims, seq["method"].as_str().unwrap()).await {
                Ok(()) => "ok".to_owned(),
                Err(e) => format!("{}:{}", e.status_code(), e.reason),
            },
        );
    }
    out
}

#[tokio::test]
async fn python_fail_fast_sequences_are_reproduced_exactly_by_the_rearm_policy() {
    let g = golden();
    for seq in g["sequences"].as_array().unwrap() {
        let want: Vec<String> = seq["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["result"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            run_sequence(seq, FailFastPolicy::RearmOnReject).await,
            want,
            "{}",
            seq["name"]
        );
    }
}

#[tokio::test]
async fn the_default_policy_follows_the_go_twin_and_recovers_one_window_after_the_failure() {
    // Hand-derived from services/shared/authzver/authzver.go (Check: inside the window it returns
    // `degraded` without storing a new `downTill`): the window is NOT extended by rejected calls.
    let g = golden();
    let by_name = |n: &str| {
        g["sequences"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == n)
            .unwrap()
            .clone()
    };

    // Python: Redis is back at t=0.5 but the call at 0.5 re-arms the window to 1.5, so t=1.2 is
    // still refused. Go: the window ends at 1.0, so t=1.2 reaches Redis and succeeds.
    let s = by_name("request_inside_window_after_recovery");
    assert_eq!(
        run_sequence(&s, FailFastPolicy::RearmOnReject).await,
        [
            "503:redis_unreachable",
            "503:redis_unreachable",
            "503:redis_unreachable"
        ]
    );
    assert_eq!(
        run_sequence(&s, FailFastPolicy::ProbeAfterWindow).await,
        ["503:redis_unreachable", "503:redis_unreachable", "ok"]
    );

    // Steady traffic every 0.4 s after Redis recovered: Python never recovers while it lasts.
    let s = by_name("steady_traffic_every_0_4s_after_recovery");
    let python = run_sequence(&s, FailFastPolicy::RearmOnReject).await;
    let go = run_sequence(&s, FailFastPolicy::ProbeAfterWindow).await;
    assert!(
        python[..11].iter().all(|r| r == "503:redis_unreachable"),
        "{python:?}"
    );
    assert_eq!(&go[..3], ["503:redis_unreachable"; 3]);
    assert!(go[3..].iter().all(|r| r == "ok"), "{go:?}");

    // Redis fails at 0.0 and 1.1; it is up from 1.5. Python re-arms at 1.5 and again at 2.2, so
    // even t=2.5 is refused. Go's window (armed by the real failure at 1.1) ends at 2.1.
    let s = by_name("second_failure_extends_window");
    assert_eq!(
        run_sequence(&s, FailFastPolicy::RearmOnReject).await,
        ["503:redis_unreachable"; 5]
    );
    assert_eq!(
        run_sequence(&s, FailFastPolicy::ProbeAfterWindow).await,
        [
            "503:redis_unreachable",
            "503:redis_unreachable",
            "503:redis_unreachable",
            "ok",
            "ok"
        ]
    );

    // Everything else is identical under both policies.
    for n in [
        "recover_without_traffic_in_window",
        "member_get_degraded_allow_in_window",
    ] {
        let s = by_name(n);
        assert_eq!(
            run_sequence(&s, FailFastPolicy::RearmOnReject).await,
            run_sequence(&s, FailFastPolicy::ProbeAfterWindow).await,
            "{n}"
        );
    }
}

#[tokio::test]
#[ignore = "needs the throwaway redis"]
async fn org_helpers_fail_open_and_list_flagged_orgs() {
    let mut raw = redis::Client::open(var("BLISS_TEST_REDIS"))
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: () = redis::cmd("FLUSHDB").query_async(&mut raw).await.unwrap();
    for o in ["org-b", "org-a", "org-\u{e9}"] {
        let _: () = redis::cmd("SET")
            .arg(format!("orgsusp:{o}"))
            .arg("1")
            .query_async(&mut raw)
            .await
            .unwrap();
    }
    let (opts, counts) = options("svc", false, FailFastPolicy::ProbeAfterWindow);
    let guard = AuthzGuard::with_store(
        Redis::open(RedisConfig::guard(var("BLISS_TEST_REDIS"))).unwrap(),
        opts,
    );
    assert!(guard.org_suspended("org-a").await);
    assert!(!guard.org_suspended("org-zzz").await);
    assert!(
        !guard.org_suspended("").await,
        "an empty id is never flagged"
    );
    assert_eq!(
        guard.suspended_orgs().await,
        ["org-a", "org-b", "org-\u{e9}"]
    );
    assert!(counts.lock().unwrap().is_empty());

    // Redis unreachable: fail OPEN, and say so in the metrics.
    let (opts, counts) = options("svc", false, FailFastPolicy::ProbeAfterWindow);
    let mut cfg = RedisConfig::guard(var("BLISS_TEST_REDIS_DOWN"));
    cfg.response_timeout = Duration::from_millis(250);
    let down = AuthzGuard::with_store(Redis::open(cfg).unwrap(), opts);
    assert!(!down.org_suspended("org-a").await);
    assert!(down.suspended_orgs().await.is_empty());
    assert_eq!(counts.lock().unwrap().get("org_flag_unavailable"), Some(&2));
}

#[test]
fn production_without_a_redis_url_refuses_to_start_and_development_runs_disabled() {
    use bliss_config::Env;
    let env = |pairs: &[(&str, &str)]| Env::from_pairs(pairs.iter().copied());
    let err =
        AuthzGuard::<Redis>::from_env(&env(&[("TB_ENV", "production")]), GuardOptions::new("s"))
            .err()
            .unwrap();
    assert_eq!(
        err.0,
        "AUTHZ_REDIS_URL (or REDIS_URL) must be set in production: authorization revocation needs Redis"
    );
    assert!(
        AuthzGuard::<Redis>::from_env(&env(&[("TB_ENV", " Prod ")]), GuardOptions::new("s"))
            .is_err(),
        "TB_ENV is trimmed and case-folded"
    );
    let dev = AuthzGuard::<Redis>::from_env(&env(&[]), GuardOptions::new("s")).unwrap();
    assert!(!dev.enabled());
    // AUTHZ_REDIS_URL wins over REDIS_URL; either one enables the guard.
    assert!(
        AuthzGuard::<Redis>::from_env(
            &env(&[("TB_ENV", "production"), ("REDIS_URL", "redis://r:6379")]),
            GuardOptions::new("s")
        )
        .unwrap()
        .enabled()
    );
    assert!(
        AuthzGuard::<Redis>::from_env(
            &env(&[
                ("TB_ENV", "production"),
                ("AUTHZ_REDIS_URL", "redis://a:6379"),
                ("REDIS_URL", "")
            ]),
            GuardOptions::new("s")
        )
        .unwrap()
        .enabled()
    );
}

#[tokio::test]
async fn a_disabled_guard_allows_everyone_but_still_requires_nothing() {
    let (opts, counts) = options("svc", false, FailFastPolicy::ProbeAfterWindow);
    let g = AuthzGuard::<Redis>::disabled(opts);
    let claims: Map<String, Value> = serde_json::from_str(r#"{"roles":["org_admin"]}"#).unwrap();
    assert!(g.check(&claims, "DELETE").await.is_ok());
    assert!(counts.lock().unwrap().is_empty());
}
