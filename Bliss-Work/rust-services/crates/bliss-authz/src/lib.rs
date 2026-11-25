//! Stale-authorization rejection shared by every service that verifies auth-svc JWTs.
//!
//! An access token embeds the holder's roles for up to its TTL (300 s), so a demoted, suspended
//! or removed person keeps their old powers until it expires. auth-svc therefore keeps a
//! monotonically increasing `authz_version` per user, stamps it into the token as the `av` claim,
//! and publishes the CURRENT value to Redis. This crate is where a service decides what to do with
//! the pair. Port of `services/shared/authz_version` (Python; Go twin `services/shared/authzver`).
//!
//! Redis layout (written only by auth-svc): `authz:v:{userId}` latest version of a user that
//! changed recently (2 h TTL); `authz:ready` sentinel refreshed by auth-svc AFTER it republished
//! every recently changed user; `orgsusp:{orgId}` (value `1`) for a suspended organization. All
//! three ride one `MGET`. **A missing key means "unchanged" only while the sentinel is present**:
//! a flushed Redis loses the sentinel, so it can never silently re-validate a revoked token.
//!
//! Decision, identical to the Python and Go guards:
//!
//! ```text
//! claim av older than Redis                       -> 401 stale_authorization
//! claim av missing/invalid (non-super-admin)      -> 401 stale_authorization
//! organization flagged (unless allow_admins+admin)-> 403 organization_suspended
//! Redis unreachable / sentinel missing / corrupt version:
//!     token holds org_admin, or method not safe   -> 503 authorization_unavailable  (FAIL CLOSED)
//!     member token on GET/HEAD/OPTIONS            -> allowed, counted as degraded_allow_*
//! super_admin                                     -> passed through (carries no version)
//! ```
//!
//! The metric result strings (`ok`, `stale`, `missing_av`, `org_suspended`, `fail_closed_*`,
//! `degraded_allow_*`, `org_flag_unavailable`) are matched by existing alert regexes: do not
//! rename them.
//!
//! Verified against the REAL Python guard over thousands of (Redis state, claims, method) cases in
//! `tests/python_parity.rs`; see the README for the deliberate differences.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bliss_config::Env;
use bliss_redis::{Redis, RedisConfig};
use serde_json::{Map, Value};

pub const KEY_PREFIX: &str = "authz:v:";
pub const ORG_KEY_PREFIX: &str = "orgsusp:";
pub const SENTINEL_KEY: &str = "authz:ready";
pub const CHANNEL: &str = "authz:changed";
pub const ORG_CHANNEL: &str = "orgsusp:changed";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthzErrorKind {
    /// 401 `stale_authorization`: the token was minted before the holder's authorization changed.
    Stale,
    /// 403 `organization_suspended`.
    OrgSuspended,
    /// 503 `authorization_unavailable`: freshness cannot be established and the request is privileged.
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct AuthzError {
    pub kind: AuthzErrorKind,
    pub reason: String,
}

impl AuthzError {
    fn new(kind: AuthzErrorKind, reason: &str) -> Self {
        Self {
            kind,
            reason: reason.to_owned(),
        }
    }

    pub fn status_code(&self) -> u16 {
        match self.kind {
            AuthzErrorKind::Stale => 401,
            AuthzErrorKind::OrgSuspended => 403,
            AuthzErrorKind::Unavailable => 503,
        }
    }

    /// The machine code the services put in their error envelope.
    pub fn code(&self) -> &'static str {
        match self.kind {
            AuthzErrorKind::Stale => "stale_authorization",
            AuthzErrorKind::OrgSuspended => "organization_suspended",
            AuthzErrorKind::Unavailable => "authorization_unavailable",
        }
    }
}

/// The Redis operations the guard needs. `bliss_redis::Redis` implements it; tests use a stub.
pub trait AuthzStore: Send + Sync {
    fn mget(
        &self,
        keys: &[&str],
    ) -> impl Future<Output = Result<Vec<Option<String>>, String>> + Send;
    fn get(&self, key: &str) -> impl Future<Output = Result<Option<String>, String>> + Send;
    fn scan_match(
        &self,
        pattern: &str,
        count: usize,
    ) -> impl Future<Output = Result<Vec<String>, String>> + Send;
}

impl AuthzStore for Redis {
    async fn mget(&self, keys: &[&str]) -> Result<Vec<Option<String>>, String> {
        Redis::mget(self, keys).await.map_err(|e| e.to_string())
    }

    async fn get(&self, key: &str) -> Result<Option<String>, String> {
        Redis::get(self, key).await.map_err(|e| e.to_string())
    }

    async fn scan_match(&self, pattern: &str, count: usize) -> Result<Vec<String>, String> {
        Redis::scan_match(self, pattern, count)
            .await
            .map_err(|e| e.to_string())
    }
}

/// What to do for requests that arrive inside the fail-fast window after a Redis failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailFastPolicy {
    /// Go twin (`authzver.go`): answer "degraded" for the window, WITHOUT extending it, so Redis is
    /// probed again one window after the last real failure. Default.
    ProbeAfterWindow,
    /// Python (`authz_version.py`): every rejected call re-arms the window, so under steady
    /// traffic (about one request a second or more) Redis is never probed again and a strict
    /// caller keeps getting 503 even after Redis recovers. Kept selectable for exact parity.
    RearmOnReject,
}

type Observer = Arc<dyn Fn(&str) + Send + Sync>;
type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

pub struct GuardOptions {
    pub service: String,
    /// auth-svc (subscription page) and notification-svc (billing notices) let owners and
    /// administrators through a suspended organization.
    pub allow_admins: bool,
    pub fail_fast: Duration,
    pub policy: FailFastPolicy,
    /// Called with the outcome string of every check. The default publishes `authz_check_total{service,result}`.
    pub observer: Observer,
    /// Seconds from any monotonic origin (tests inject a fake clock).
    pub clock: Clock,
}

impl GuardOptions {
    pub fn new(service: impl Into<String>) -> Self {
        let origin = std::time::Instant::now();
        let service = service.into();
        let metric_service = service.clone();
        Self {
            service,
            allow_admins: false,
            fail_fast: Duration::from_secs(1),
            policy: FailFastPolicy::ProbeAfterWindow,
            // Default: publish `authz_check_total{service,result}` exactly as `authz_version.py` does. The
            // AuthzFailClosed and AuthzDegradedFallback alerts (prometheus/rules/authorization.yml) read it, so a
            // service that forgot to wire an observer would silently drop out of both. `result` is one of a fixed
            // set of outcome strings (bounded cardinality).
            observer: Arc::new(move |result| {
                metrics::counter!(
                    "authz_check_total",
                    "service" => metric_service.clone(),
                    "result" => result.to_owned()
                )
                .increment(1);
            }),
            clock: Arc::new(move || origin.elapsed().as_secs_f64()),
        }
    }
}

pub struct AuthzGuard<S = Redis> {
    store: Option<S>,
    opts: GuardOptions,
    down_until: Mutex<f64>,
}

/// Why a guard could not be built: a service that cannot see revocations must not run in
/// production.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct StartupError(pub String);

impl AuthzGuard<Redis> {
    /// `AUTHZ_REDIS_URL` (else `REDIS_URL`) and `TB_ENV` from the environment, so a service needs no
    /// new setting to adopt the guard.
    pub fn from_env(env: &Env, opts: GuardOptions) -> Result<Self, StartupError> {
        let url = env
            .get("AUTHZ_REDIS_URL")
            .filter(|v| !v.is_empty())
            .or_else(|| env.get("REDIS_URL"))
            .unwrap_or("");
        let environment = env.get("TB_ENV").unwrap_or("development");
        Self::build(url, environment, opts)
    }

    /// An unset URL is a startup failure in production and an explicitly disabled guard elsewhere
    /// (dev/test stacks without Redis). 250 ms connect / 250 ms per command, no retries.
    pub fn build(url: &str, environment: &str, opts: GuardOptions) -> Result<Self, StartupError> {
        if url.is_empty() {
            if bliss_config::py::is_production(environment) {
                return Err(StartupError("AUTHZ_REDIS_URL (or REDIS_URL) must be set in production: authorization revocation needs Redis".to_owned()));
            }
            return Ok(Self::disabled(opts));
        }
        let redis = Redis::open(RedisConfig::guard(url))
            .map_err(|e| StartupError(format!("authz redis url: {e}")))?;
        Ok(Self::with_store(redis, opts))
    }
}

/// Python's `claims.get(k) or default` truthiness for the JSON values a claim can hold.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python's `repr(str)`: single quotes unless the string holds a `'` and no `"`; backslash, the
/// chosen quote, `\n`, `\r`, `\t` escaped; other control characters as `\xNN`. (Exotic
/// non-printable Unicode is written raw.)
fn py_repr_str(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python `repr(x)` of a JSON value (`None`, `True`, `1`, `1.5`, `'a'`, `[1, 'x']`, `{'k': 1}`).
/// Integers beyond 64 bits arrive as floats (serde_json has no big integers) and so are
/// formatted as floats here.
pub fn py_repr(v: &Value) -> String {
    match v {
        Value::Null => "None".to_owned(),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => i.to_string(),
            (_, Some(u)) => u.to_string(),
            _ => n
                .as_f64()
                .map_or_else(|| n.to_string(), bliss_observability::python_float_repr),
        },
        Value::String(s) => py_repr_str(s),
        Value::Array(a) => format!("[{}]", a.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", py_repr_str(k), py_repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Python `str(x)` for a claim value: a string as is, anything else as its `repr`.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => py_repr(other),
    }
}

/// `needle in roles` with Python's semantics for the shapes `roles` can take: a list (element
/// equality), a string (substring) or an object (key). `None` means Python would raise
/// `TypeError` (a number or boolean).
fn roles_contain(roles: Option<&Value>, needle: &str) -> Option<bool> {
    match roles {
        None => Some(false),
        Some(Value::Array(a)) => Some(a.iter().any(|e| e.as_str() == Some(needle))),
        Some(Value::String(s)) => Some(s.contains(needle)),
        Some(Value::Object(o)) => Some(o.contains_key(needle)),
        Some(_) => None,
    }
}

/// `any(r in PRIVILEGED_ROLES for r in roles)`: iterating a string yields characters, so only a
/// list element or an object key can equal `org_admin`.
fn privileged(roles: Option<&Value>) -> bool {
    match roles {
        Some(Value::Array(a)) => a.iter().any(|e| e.as_str() == Some("org_admin")),
        Some(Value::Object(o)) => o.contains_key("org_admin"),
        _ => false,
    }
}

fn is_safe_method(method: &str) -> bool {
    let m = if method.is_empty() {
        "POST".to_owned()
    } else {
        method.to_uppercase()
    };
    matches!(m.as_str(), "GET" | "HEAD" | "OPTIONS")
}

/// Python `int(str)` for the shapes a version can take: optional surrounding whitespace, an
/// optional sign, ASCII digits with single `_` separators between digits. (Non-ASCII digits,
/// which Python also accepts, are treated as corrupt here: auth-svc writes ASCII decimal.)
/// Values beyond `i128` saturate, which compares the same way against any real `av`.
pub fn py_int(s: &str) -> Option<i128> {
    let t = s.trim();
    let (neg, body) = match t.as_bytes().first()? {
        b'+' => (false, &t[1..]),
        b'-' => (true, &t[1..]),
        _ => (false, t),
    };
    let b = body.as_bytes();
    if b.first().is_none_or(|c| !c.is_ascii_digit())
        || b.last().is_none_or(|c| !c.is_ascii_digit())
        || body.contains("__")
        || !b.iter().all(|c| c.is_ascii_digit() || *c == b'_')
    {
        return None;
    }
    let digits: String = body.chars().filter(|c| *c != '_').collect();
    let mag = digits.parse::<i128>().unwrap_or(i128::MAX);
    Some(if neg { -mag } else { mag })
}

impl<S: AuthzStore> AuthzGuard<S> {
    pub fn with_store(store: S, opts: GuardOptions) -> Self {
        Self {
            store: Some(store),
            opts,
            down_until: Mutex::new(0.0),
        }
    }

    /// A guard with no Redis: allows everything (non-production only; see [`AuthzGuard::build`]).
    pub fn disabled(opts: GuardOptions) -> Self {
        Self {
            store: None,
            opts,
            down_until: Mutex::new(0.0),
        }
    }

    pub fn enabled(&self) -> bool {
        self.store.is_some()
    }

    fn count(&self, result: &str) {
        (self.opts.observer)(result);
    }

    fn now(&self) -> f64 {
        (self.opts.clock)()
    }

    fn down_until(&self) -> f64 {
        self.down_until.lock().map_or(0.0, |g| *g)
    }

    fn arm(&self) {
        if let Ok(mut g) = self.down_until.lock() {
            *g = self.now() + self.opts.fail_fast.as_secs_f64();
        }
    }

    fn degraded(&self, strict: bool, reason: &str) -> Result<(), AuthzError> {
        if strict {
            self.count(&format!("fail_closed_{reason}"));
            return Err(AuthzError::new(AuthzErrorKind::Unavailable, reason));
        }
        self.count(&format!("degraded_allow_{reason}"));
        Ok(())
    }

    /// Decide whether a request carrying `claims` (already signature-verified) may proceed.
    pub async fn check(&self, claims: &Map<String, Value>, method: &str) -> Result<(), AuthzError> {
        let roles = claims.get("roles").filter(|v| truthy(v));
        let Some(is_super) = roles_contain(roles, "super_admin") else {
            return Err(AuthzError::new(
                AuthzErrorKind::Unavailable,
                "invalid_roles",
            ));
        };
        if is_super {
            return Ok(());
        }
        let Some(store) = &self.store else {
            return Ok(());
        };

        // Python: `isinstance(av, int) and not bool and av >= 1` (a float such as `2.0` is NOT an int).
        let av_ok = claims.get("av").is_some_and(|v| {
            v.as_i64().is_some_and(|n| n >= 1) || v.as_u64().is_some_and(|n| n >= 1)
        });
        if !av_ok {
            self.count("missing_av");
            return Err(AuthzError::new(AuthzErrorKind::Stale, "missing_av"));
        }
        let av = claims
            .get("av")
            .and_then(|v| {
                v.as_i64()
                    .map(i128::from)
                    .or_else(|| v.as_u64().map(i128::from))
            })
            .unwrap_or(0);
        let strict = privileged(roles) || !is_safe_method(method);
        let sub = claims
            .get("sub")
            .filter(|v| truthy(v))
            .map(py_str)
            .unwrap_or_default();
        if sub.is_empty() {
            return Err(AuthzError::new(AuthzErrorKind::Stale, "missing_sub"));
        }
        let org_id = claims
            .get("org_id")
            .filter(|v| truthy(v))
            .map_or_else(|| "-".to_owned(), py_str);

        let in_window = self.now() < self.down_until();
        let fetched = if in_window {
            Err("authz redis marked down".to_owned())
        } else {
            store
                .mget(&[
                    SENTINEL_KEY,
                    &format!("{KEY_PREFIX}{sub}"),
                    &format!("{ORG_KEY_PREFIX}{org_id}"),
                ])
                .await
        };
        let values = match fetched {
            Ok(v) if v.len() == 3 => v,
            other => {
                let _ = other;
                if !in_window || self.opts.policy == FailFastPolicy::RearmOnReject {
                    self.arm();
                }
                return self.degraded(strict, "redis_unreachable");
            }
        };
        let (sentinel, current, org_flag) = (&values[0], &values[1], &values[2]);
        if sentinel.is_none() {
            return self.degraded(strict, "sentinel_missing");
        }
        if let Some(raw) = current {
            match py_int(raw) {
                None => return self.degraded(strict, "corrupt_version"),
                Some(cur) if av < cur => {
                    self.count("stale");
                    return Err(AuthzError::new(AuthzErrorKind::Stale, "stale_version"));
                }
                Some(_) => {}
            }
        }
        if org_flag.is_some() {
            let admin_passes =
                self.opts.allow_admins && roles_contain(roles, "org_admin").unwrap_or(false);
            if !admin_passes {
                self.count("org_suspended");
                return Err(AuthzError::new(
                    AuthzErrorKind::OrgSuspended,
                    "organization_suspended",
                ));
            }
        }
        self.count("ok");
        Ok(())
    }

    /// For code paths with no JWT (signed links, background workers): is this organization
    /// flagged? Fails OPEN on any Redis problem and counts it as `org_flag_unavailable`.
    pub async fn org_suspended(&self, org_id: &str) -> bool {
        let Some(store) = &self.store else {
            return false;
        };
        if org_id.is_empty() {
            return false;
        }
        match store.get(&format!("{ORG_KEY_PREFIX}{org_id}")).await {
            Ok(v) => v.is_some(),
            Err(_) => {
                self.count("org_flag_unavailable");
                false
            }
        }
    }

    /// Every organization currently flagged, for workers that sweep ACROSS organizations and must
    /// leave suspended ones alone. Fails OPEN (an empty list) on any Redis problem.
    pub async fn suspended_orgs(&self) -> Vec<String> {
        let Some(store) = &self.store else {
            return Vec::new();
        };
        match store.scan_match(&format!("{ORG_KEY_PREFIX}*"), 500).await {
            Ok(keys) => keys
                .into_iter()
                .map(|k| k[ORG_KEY_PREFIX.len()..].to_owned())
                .collect(),
            Err(_) => {
                self.count("org_flag_unavailable");
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_int_grammar() {
        for (s, want) in [
            ("5", Some(5)),
            (" 5 ", Some(5)),
            ("+5", Some(5)),
            ("-3", Some(-3)),
            ("5_0", Some(50)),
            ("010", Some(10)),
            ("0", Some(0)),
            ("", None),
            ("abc", None),
            ("5__0", None),
            ("_5", None),
            ("5_", None),
            ("5.0", None),
            ("0x10", None),
            ("\u{ff15}", None),
        ] {
            assert_eq!(py_int(s), want, "{s:?}");
        }
        assert_eq!(
            py_int("99999999999999999999999999999999999999999999"),
            Some(i128::MAX)
        );
    }

    #[test]
    fn methods() {
        for m in ["GET", "get", "Head", "options"] {
            assert!(is_safe_method(m), "{m}");
        }
        for m in ["POST", "PUT", "DELETE", "PATCH", ""] {
            assert!(!is_safe_method(m), "{m:?}");
        }
    }
}
