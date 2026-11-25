//! The hardened JWKS cache (`services/shared/jwks_auth`).
//!
//! * **Single-flight**: one refresh at a time. A cache expiry under concurrent load causes ONE
//!   fetch, not one per in-flight request.
//! * **kid-miss cooldown**: a token whose `kid` is unknown (or that has no usable key) may force
//!   at most one extra refresh per cooldown (10 s). `kid` is unauthenticated, caller-chosen input,
//!   so without this a flood of bogus kids is a flood of fetches aimed at auth-svc's keystore.
//!   (The cooldown starts when the refresh is attempted, so it also applies after a failed one.)
//! * **Retry + breaker** on the fetch (3 attempts; 5 consecutive failures open the breaker for
//!   30 s), so a down auth-svc degrades to fast failures instead of every request blocking on the
//!   timeout.
//! * Keys: only `kty=OKP`, `crv=Ed25519` entries with a non-empty `kid` and `x`. A refresh REPLACES
//!   the key set; a refresh that fails (fetch, shape or key bytes) leaves the old keys in place.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::resilience::{
    AttemptError, CircuitBreaker, CircuitOpen, Clock, RetryError, RetryPolicy, random_fraction,
    retry_async,
};

/// Where the JWKS document comes from.
pub trait JwksFetcher: Send + Sync {
    fn fetch(
        &self,
        request_id: Option<&str>,
    ) -> impl Future<Output = Result<Value, AttemptError>> + Send;
}

/// `GET` the JWKS URL over HTTP: 3 s total timeout, no redirects (any non-2xx is an error; 5xx and
/// transport failures are transient), `X-Request-Id` forwarded when known.
pub struct HttpJwksFetcher {
    url: String,
    http: reqwest::Client,
}

impl HttpJwksFetcher {
    pub fn new(url: impl Into<String>, timeout: Duration) -> Self {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            url: url.into(),
            http,
        }
    }
}

impl JwksFetcher for HttpJwksFetcher {
    async fn fetch(&self, request_id: Option<&str>) -> Result<Value, AttemptError> {
        let mut req = self.http.get(&self.url);
        if let Some(id) = request_id.filter(|i| !i.is_empty()) {
            req = req.header("X-Request-Id", id);
        }
        let resp = req.send().await.map_err(|e| AttemptError {
            message: e.to_string(),
            transient: true,
        })?;
        let status = resp.status();
        if !status.is_success() {
            return Err(AttemptError {
                message: format!("HTTP {}", status.as_u16()),
                transient: status.is_server_error(),
            });
        }
        resp.json::<Value>().await.map_err(|e| AttemptError {
            message: format!("invalid JWKS JSON: {e}"),
            transient: false,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// The breaker is open: fail fast (503 `auth keys unavailable`).
    #[error("{0}")]
    CircuitOpen(CircuitOpen),
    /// The fetch (after retries) or the document failed (503 `auth keys unavailable`).
    #[error("{0}")]
    Fetch(String),
}

/// Called before each retry sleep with (attempt, error, delay seconds): feeds `jwks_fetch_retry` logs.
pub type RetryObserver = Arc<dyn Fn(u32, &AttemptError, f64) + Send + Sync>;

pub struct JwksConfig {
    pub cache_ttl: f64,
    pub kid_miss_cooldown: f64,
    pub fail_max: u32,
    pub reset_timeout: Duration,
    pub breaker_name: String,
    pub retry: RetryPolicy,
    /// Seconds from any monotonic origin.
    pub clock: Clock,
    /// `delay = jitter(ceiling)`; tests inject a deterministic one.
    pub jitter: Arc<dyn Fn(f64) -> f64 + Send + Sync>,
    pub on_refresh: Arc<dyn Fn(usize) + Send + Sync>,
    pub on_retry: RetryObserver,
}

impl Default for JwksConfig {
    fn default() -> Self {
        let origin = std::time::Instant::now();
        Self {
            cache_ttl: 300.0,
            kid_miss_cooldown: 10.0,
            fail_max: 5,
            reset_timeout: Duration::from_secs(30),
            breaker_name: "jwks".to_owned(),
            retry: RetryPolicy::default(),
            clock: Arc::new(move || origin.elapsed().as_secs_f64()),
            jitter: Arc::new(|ceiling| ceiling * random_fraction()),
            on_refresh: Arc::new(|_| {}),
            on_retry: Arc::new(|_, _, _| {}),
        }
    }
}

struct State {
    keys: HashMap<String, [u8; 32]>,
    fetched_at: f64,
    last_kid_miss_refresh: f64,
}

pub struct JwksCache<F> {
    fetcher: F,
    cfg: JwksConfig,
    breaker: CircuitBreaker,
    state: Mutex<State>,
}

impl<F: JwksFetcher> JwksCache<F> {
    pub fn new(fetcher: F, cfg: JwksConfig) -> Self {
        let breaker = CircuitBreaker::new(
            cfg.breaker_name.clone(),
            cfg.fail_max,
            cfg.reset_timeout,
            Arc::clone(&cfg.clock),
        );
        let state = State {
            keys: HashMap::new(),
            fetched_at: 0.0,
            last_kid_miss_refresh: -cfg.kid_miss_cooldown,
        };
        Self {
            fetcher,
            cfg,
            breaker,
            state: Mutex::new(state),
        }
    }

    fn now(&self) -> f64 {
        (self.cfg.clock)()
    }

    async fn fetch_document(&self, request_id: Option<&str>) -> Result<Value, KeyError> {
        retry_async(
            || self.fetcher.fetch(request_id),
            &self.cfg.retry,
            &self.breaker,
            &*self.cfg.jitter,
            &*self.cfg.on_retry,
        )
        .await
        .map_err(|e| match e {
            RetryError::CircuitOpen(c) => KeyError::CircuitOpen(c),
            RetryError::Failed(a) => KeyError::Fetch(a.message),
        })
    }

    /// Replace the key set from a fresh document (the caller holds the state lock, which is the
    /// single-flight lock).
    async fn refresh(&self, state: &mut State, request_id: Option<&str>) -> Result<(), KeyError> {
        let doc = self.fetch_document(request_id).await?;
        let keys = parse_keys(&doc).map_err(KeyError::Fetch)?;
        state.fetched_at = self.now();
        let n = keys.len();
        state.keys = keys;
        (self.cfg.on_refresh)(n);
        Ok(())
    }

    /// The key for `kid`, or the only active key when `kid` is absent/falsy. `kid` is the raw JSON
    /// value of the header field.
    fn resolve(state: &State, kid: Option<&Value>) -> Option<[u8; 32]> {
        let falsy = kid.is_none_or(|v| !bliss_authz::truthy(v));
        if !falsy {
            return match kid {
                Some(Value::String(s)) => state.keys.get(s).copied(),
                _ => None, // a number/bool never names a key; Python would raise for a list or object
            };
        }
        // No kid: resolves only when exactly one key is active (ambiguous otherwise).
        (state.keys.len() == 1)
            .then(|| state.keys.values().next().copied())
            .flatten()
    }

    /// Resolve the Ed25519 public key (32 raw bytes) for `kid`, refreshing first when the cache is
    /// stale or empty. `Ok(None)`: no such key (the caller answers 401 `unknown signing key`).
    pub async fn get_key(
        &self,
        kid: Option<&Value>,
        request_id: Option<&str>,
    ) -> Result<Option<[u8; 32]>, KeyError> {
        {
            let mut state = self.state.lock().await;
            let fresh =
                !state.keys.is_empty() && (self.now() - state.fetched_at) <= self.cfg.cache_ttl;
            if !fresh {
                self.refresh(&mut state, request_id).await?;
            }
        }
        let (mut key, miss_refresh_allowed) = {
            let state = self.state.lock().await;
            (
                Self::resolve(&state, kid),
                (self.now() - state.last_kid_miss_refresh) >= self.cfg.kid_miss_cooldown,
            )
        };
        if key.is_none() && miss_refresh_allowed {
            let mut state = self.state.lock().await;
            // Re-check inside the lock so callers that queued behind one refresh do not each
            // trigger another.
            if Self::resolve(&state, kid).is_none()
                && (self.now() - state.last_kid_miss_refresh) >= self.cfg.kid_miss_cooldown
            {
                state.last_kid_miss_refresh = self.now();
                self.refresh(&mut state, request_id).await?;
            }
            key = Self::resolve(&state, kid);
        }
        Ok(key)
    }
}

fn parse_keys(doc: &Value) -> Result<HashMap<String, [u8; 32]>, String> {
    let list = match doc {
        Value::Object(o) => match o.get("keys") {
            None => return Ok(HashMap::new()),
            Some(Value::Array(a)) => a,
            Some(_) => return Err("JWKS `keys` is not a list".to_owned()),
        },
        _ => return Err("JWKS document is not an object".to_owned()),
    };
    let mut keys = HashMap::new();
    for jwk in list {
        let Value::Object(o) = jwk else {
            return Err("JWKS entry is not an object".to_owned());
        };
        if o.get("kty").and_then(Value::as_str) != Some("OKP")
            || o.get("crv").and_then(Value::as_str) != Some("Ed25519")
        {
            continue;
        }
        let (Some(kid), Some(x)) = (
            o.get("kid").filter(|v| bliss_authz::truthy(v)),
            o.get("x").filter(|v| bliss_authz::truthy(v)),
        ) else {
            continue;
        };
        let (Some(kid), Some(x)) = (kid.as_str(), x.as_str()) else {
            continue;
        };
        let raw = URL_SAFE_NO_PAD
            .decode(x.trim_end_matches('='))
            .map_err(|_| "JWKS key is not valid base64url".to_owned())?;
        let raw: [u8; 32] = raw
            .try_into()
            .map_err(|_| "JWKS Ed25519 key is not 32 bytes".to_owned())?;
        keys.insert(kid.to_owned(), raw);
    }
    Ok(keys)
}
