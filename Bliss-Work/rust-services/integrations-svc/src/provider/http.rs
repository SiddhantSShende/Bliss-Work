//! One pooled HTTP client for every provider call, plus the legacy retry/breaker semantics
//! (`services/shared/resilience`, `app/providers/httpclient.py`).
//!
//! Semantics preserved:
//!
//! * `retry`: up to 3 attempts, delay uniform in `[0, min(2.0, 0.2 * 2^(attempt-1))]`.
//! * Transient = HTTP status >= 500 or any transport error. The breaker counts transient
//!   failures; an answered non-transient error counts as a success.
//! * `idempotent = false` narrows retrying to failures that PROVE nothing was sent (connection
//!   never established). A read timeout after the request left the process is never retried.
//! * Redirects are not followed and every non-2xx status is an error, like `httpx` +
//!   `raise_for_status()`.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use bliss_auth::resilience::{CircuitBreaker, CircuitOpen, random_fraction};
use reqwest::{Client, Method, RequestBuilder, Response};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpFailure {
    /// The provider answered with a non-2xx status (`httpx.HTTPStatusError`).
    Status(u16),
    /// The connection was never established: the provider saw nothing.
    Connect(String),
    /// Any other transport failure (read timeout, reset, protocol): the request may have been
    /// processed.
    Transport(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProviderError {
    /// `OAuthError`: the token endpoint answered 4xx with a verdict about this exact request.
    Oauth(String),
    /// `SlackError` / `GmailError` / `MicrosoftError`: definitive, retrying will not help.
    Definitive(String),
    /// 401: the access token is expired or revoked.
    Auth(String),
    /// 429 and provider-specific throttling.
    RateLimited {
        message: String,
        retry_after: Option<f64>,
    },
    /// Microsoft: Graph may have accepted a non-idempotent send before erroring.
    AmbiguousDelivery(String),
    Http(HttpFailure),
    CircuitOpen(String),
    /// A 2xx whose body was not the JSON the legacy code expects. The request was issued.
    Decode(String),
}

impl ProviderError {
    pub fn transient(&self) -> bool {
        match self {
            Self::Http(HttpFailure::Status(code)) => *code >= 500,
            Self::Http(HttpFailure::Connect(_) | HttpFailure::Transport(_)) => true,
            _ => false,
        }
    }

    pub fn pre_send(&self) -> bool {
        matches!(self, Self::Http(HttpFailure::Connect(_)))
    }
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Oauth(m) | Self::Definitive(m) | Self::Auth(m) | Self::Decode(m) => {
                f.write_str(m)
            }
            Self::AmbiguousDelivery(m) => f.write_str(m),
            Self::RateLimited { message, .. } => f.write_str(message),
            Self::Http(HttpFailure::Status(code)) => write!(f, "HTTP status {code}"),
            Self::Http(HttpFailure::Connect(m) | HttpFailure::Transport(m)) => f.write_str(m),
            Self::CircuitOpen(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ProviderError {}

impl From<CircuitOpen> for ProviderError {
    fn from(value: CircuitOpen) -> Self {
        Self::CircuitOpen(value.0)
    }
}

/// Base URLs of the provider APIs. `Default` is the real endpoints; tests substitute local ones.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub slack_api: String,
    pub gmail_api: String,
    pub graph_api: String,
    pub google_revoke: String,
    pub google_authorize: String,
    pub google_token: String,
    pub google_userinfo: String,
    pub ms_login_base: String,
    pub ms_userinfo: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            slack_api: "https://slack.com/api".into(),
            gmail_api: "https://gmail.googleapis.com/gmail/v1".into(),
            graph_api: "https://graph.microsoft.com/v1.0".into(),
            google_revoke: "https://oauth2.googleapis.com/revoke".into(),
            google_authorize: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            google_token: "https://oauth2.googleapis.com/token".into(),
            google_userinfo: "https://openidconnect.googleapis.com/v1/userinfo".into(),
            ms_login_base: "https://login.microsoftonline.com".into(),
            ms_userinfo: "https://graph.microsoft.com/v1.0/me".into(),
        }
    }
}

fn monotonic() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn breaker(name: &str) -> CircuitBreaker {
    CircuitBreaker::new(name, 5, Duration::from_secs(30), Arc::new(monotonic))
}

/// Releases a half-open probe when the attempt's future is dropped mid-flight.
struct AttemptGuard<'a> {
    breaker: &'a CircuitBreaker,
    done: bool,
}

impl Drop for AttemptGuard<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.breaker.on_cancelled();
        }
    }
}

pub struct Breakers {
    pub oauth: CircuitBreaker,
    pub slack: CircuitBreaker,
    pub gmail: CircuitBreaker,
    pub microsoft: CircuitBreaker,
}

pub struct ProviderHttp {
    /// 10 s per phase: oauth + slack.
    short: Client,
    /// 15 s per phase: gmail + graph.
    long: Client,
    pub endpoints: Endpoints,
    pub breakers: Breakers,
    pub jitter: Arc<dyn Fn(f64) -> f64 + Send + Sync>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timeout {
    Short,
    Long,
}

fn build_client(phase: Duration) -> Result<Client, reqwest::Error> {
    Client::builder()
        .connect_timeout(phase)
        .read_timeout(phase)
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(10)
        .user_agent("integrations-svc")
        .build()
}

impl ProviderHttp {
    pub fn new(endpoints: Endpoints) -> Result<Self, ProviderError> {
        Self::with_phase_timeouts(endpoints, Duration::from_secs(10), Duration::from_secs(15))
    }

    /// Per-phase (connect / read) timeouts for the 10 s (oauth, slack) and 15 s (gmail, graph)
    /// client classes. Production uses [`Self::new`]; tests shorten them to exercise timeouts.
    pub fn with_phase_timeouts(
        endpoints: Endpoints,
        short_phase: Duration,
        long_phase: Duration,
    ) -> Result<Self, ProviderError> {
        let short = build_client(short_phase)
            .map_err(|e| ProviderError::Definitive(format!("http client: {e}")))?;
        let long = build_client(long_phase)
            .map_err(|e| ProviderError::Definitive(format!("http client: {e}")))?;
        Ok(Self {
            short,
            long,
            endpoints,
            breakers: Breakers {
                oauth: breaker("oauth"),
                slack: breaker("slack"),
                gmail: breaker("gmail"),
                microsoft: breaker("microsoft"),
            },
            jitter: Arc::new(|ceiling| ceiling * random_fraction()),
        })
    }

    pub fn request(&self, timeout: Timeout, method: Method, url: &str) -> RequestBuilder {
        match timeout {
            Timeout::Short => self.short.request(method, url),
            Timeout::Long => self.long.request(method, url),
        }
    }

    /// Send a request and read the whole body. Non-2xx is NOT an error here: callers classify
    /// statuses themselves (each provider has its own mapping).
    pub async fn send(
        &self,
        builder: RequestBuilder,
    ) -> Result<(u16, reqwest::header::HeaderMap, Vec<u8>), ProviderError> {
        let response: Response = builder.send().await.map_err(classify)?;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response.bytes().await.map_err(classify)?;
        Ok((status, headers, body.to_vec()))
    }

    /// `retry_async(fn, attempts=3, breaker=..., idempotent=...)`.
    pub async fn retry<T, Fut>(
        &self,
        breaker: &CircuitBreaker,
        idempotent: bool,
        mut attempt_fn: impl FnMut() -> Fut,
    ) -> Result<T, ProviderError>
    where
        Fut: std::future::Future<Output = Result<T, ProviderError>>,
    {
        const ATTEMPTS: u32 = 3;
        let mut attempt = 1u32;
        loop {
            breaker.before()?;
            let mut guard = AttemptGuard {
                breaker,
                done: false,
            };
            let result = attempt_fn().await;
            guard.done = true;
            match result {
                Ok(value) => {
                    breaker.on_success();
                    return Ok(value);
                }
                Err(error) => {
                    let transient = error.transient();
                    if transient {
                        breaker.on_failure();
                    } else {
                        breaker.on_success();
                    }
                    let retryable = if idempotent {
                        transient
                    } else {
                        transient && error.pre_send()
                    };
                    if !retryable || attempt >= ATTEMPTS {
                        return Err(error);
                    }
                    let ceiling = 2.0f64.min(0.2 * f64::from(2u32.pow(attempt - 1)));
                    let delay = (self.jitter)(ceiling).max(0.0);
                    tokio::time::sleep(Duration::from_secs_f64(delay)).await;
                    attempt += 1;
                }
            }
        }
    }
}

fn classify(error: reqwest::Error) -> ProviderError {
    // reqwest error text may carry the request URL; none of ours carry credentials (secrets
    // travel in headers and bodies only), but the source chain is dropped to be safe.
    let message = if error.is_timeout() {
        "request timed out".to_owned()
    } else if error.is_connect() {
        "connection failed".to_owned()
    } else {
        "transport error".to_owned()
    };
    if error.is_connect() {
        ProviderError::Http(HttpFailure::Connect(message))
    } else {
        ProviderError::Http(HttpFailure::Transport(message))
    }
}

/// `r.raise_for_status()`: any non-2xx is an error.
pub fn raise_for_status(status: u16) -> Result<(), ProviderError> {
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(ProviderError::Http(HttpFailure::Status(status)))
    }
}

/// Parse `Retry-After` the way the legacy does: only an all-digit value is honoured.
pub fn retry_after_seconds(headers: &reqwest::header::HeaderMap) -> Option<f64> {
    let raw = headers.get("retry-after")?.to_str().ok()?;
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        raw.parse::<f64>().ok()
    } else {
        None
    }
}

pub fn json_body(body: &[u8]) -> Result<serde_json::Value, ProviderError> {
    serde_json::from_slice(body)
        .map_err(|_| ProviderError::Decode("provider returned a malformed JSON body".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn http() -> ProviderHttp {
        let mut http = ProviderHttp::new(Endpoints::default()).unwrap();
        http.jitter = Arc::new(|_| 0.0);
        http
    }

    #[tokio::test]
    async fn idempotent_calls_retry_every_transient_failure_up_to_three_attempts() {
        let http = http();
        let calls = AtomicU32::new(0);
        let result: Result<(), _> = http
            .retry(&http.breakers.slack, true, || {
                calls.fetch_add(1, Ordering::SeqCst);
                async { Err(ProviderError::Http(HttpFailure::Status(503))) }
            })
            .await;
        assert!(matches!(
            result,
            Err(ProviderError::Http(HttpFailure::Status(503)))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn non_idempotent_calls_retry_only_when_nothing_was_sent() {
        let http = http();
        for (failure, expected_calls) in [
            (HttpFailure::Transport("read timeout".into()), 1),
            (HttpFailure::Status(503), 1),
            (HttpFailure::Connect("refused".into()), 3),
        ] {
            let calls = AtomicU32::new(0);
            let _: Result<(), _> = http
                .retry(&http.breakers.gmail, false, || {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let failure = failure.clone();
                    async move { Err(ProviderError::Http(failure)) }
                })
                .await;
            assert_eq!(calls.load(Ordering::SeqCst), expected_calls);
        }
    }

    #[tokio::test]
    async fn definitive_failures_are_never_retried_and_close_the_breaker() {
        let http = http();
        let calls = AtomicU32::new(0);
        let result: Result<(), _> = http
            .retry(&http.breakers.microsoft, true, || {
                calls.fetch_add(1, Ordering::SeqCst);
                async { Err(ProviderError::Oauth("400: invalid_grant".into())) }
            })
            .await;
        assert!(matches!(result, Err(ProviderError::Oauth(_))));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            http.breakers.microsoft.state(),
            bliss_auth::resilience::BreakerState::Closed
        );
    }

    #[tokio::test]
    async fn five_consecutive_transient_failures_open_the_breaker_and_fail_fast() {
        let http = http();
        for _ in 0..2 {
            let _: Result<(), _> = http
                .retry(&http.breakers.oauth, true, || async {
                    Err(ProviderError::Http(HttpFailure::Status(500)))
                })
                .await;
        }
        let calls = AtomicU32::new(0);
        let result: Result<(), _> = http
            .retry(&http.breakers.oauth, true, || {
                calls.fetch_add(1, Ordering::SeqCst);
                async { Ok(()) }
            })
            .await;
        assert!(
            matches!(result, Err(ProviderError::CircuitOpen(_))),
            "{result:?}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0, "no call while open");
    }

    #[test]
    fn retry_after_accepts_only_digit_strings() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("retry-after", "30".parse().unwrap());
        assert_eq!(retry_after_seconds(&headers), Some(30.0));
        headers.insert(
            "retry-after",
            "Wed, 21 Oct 2026 07:28:00 GMT".parse().unwrap(),
        );
        assert_eq!(retry_after_seconds(&headers), None);
        headers.insert("retry-after", "-1".parse().unwrap());
        assert_eq!(retry_after_seconds(&headers), None);
    }
}
