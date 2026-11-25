//! Rate limits (`app/rate_limit.py`). Owner decision D-06 (slowapi bucket compatibility) is OPEN.
//!
//! Two limiters, as in legacy:
//!
//! 1. **Sensitive per-endpoint limiter** (`SensitiveRateLimitMiddleware`): NOT slowapi, a hand-written fixed window
//!    keyed by `(METHOD, exact path, client ip)`. Its Redis key is `authrl:<METHOD>:<path>:<ip>` (`INCR`; on the first hit
//!    `EXPIRE window`; later hits read `TTL`, re-arming a missing TTL). It is therefore BUCKET-COMPATIBLE with the Python
//!    replicas: the table below reproduces every legacy number and window. On any Redis error it falls back to an in-process
//!    window (per replica), exactly as legacy. Retry-After is the remaining TTL (>= 1).
//! 2. **Default limiter** (slowapi `default_limits=["120/minute"]`, key `user:<id>` else `ip:<ip>`, `swallow_errors=True`,
//!    headers enabled). The slowapi/`limits` key text and window algorithm are library internals not in the repository
//!    (D-06), so this is the Rust fixed-window `INCR` limiter the other Rust services use (`auth-svc:ratelimit:<key>:<window>`,
//!    120 per 60 s window, in-process fallback when the storage URI is `memory://`, FAIL OPEN on Redis errors). It does NOT share
//!    buckets with running Python replicas: during a mixed rollout the effective ceiling per caller is up to 2x. Scope is
//!    global per key (all routes share one bucket), which is how slowapi's `default_limits` middleware applies it.
//!
//! The 429 body is `{"error":{"code":"rate_limited","message":"too many requests","requestId":<inbound x-request-id or "">}}`
//! with `X-Request-Id` and `Retry-After` (`60` for the default limiter).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::redisx::Rx;

pub const DEFAULT_LIMIT: u64 = 120;
pub const DEFAULT_WINDOW_SECONDS: u64 = 60;
const MAX_BUCKETS: usize = 100_000;
const MAX_WINDOW: u64 = 60;

/// `_SENSITIVE_LIMITS`: (method, path) -> (max requests, window seconds). `captcha_per_minute` is
/// `settings.captcha_rate_limit_per_minute`.
pub fn sensitive_rule(method: &str, path: &str, captcha_per_minute: i64) -> Option<(u64, u64)> {
    let rule = match (method, path) {
        ("POST", "/auth/login") => (10, 60),
        ("POST", "/auth/super-admin/login") => (5, 60),
        ("POST", "/auth/org/ownership/transfer") => (5, 60),
        ("POST", "/auth/org/delete") => (5, 60),
        ("POST", "/auth/org/delete/cancel") => (10, 60),
        ("POST", "/auth/orgs") => (5, 60),
        ("POST", "/auth/billing/handover") => (10, 60),
        ("POST", "/auth/billing/refresh") => (6, 60),
        ("POST", "/auth/refresh") => (30, 60),
        ("POST", "/auth/password/forgot") => (3, 60),
        ("POST", "/auth/password/reset") => (5, 60),
        ("POST", "/auth/password/change") => (5, 60),
        ("POST", "/auth/support") => (3, 60),
        ("GET", "/auth/password/reset/verify") => (10, 60),
        ("POST", "/auth/email/resend") => (3, 60),
        ("POST", "/auth/email/verify") => (10, 60),
        ("GET", "/auth/email/verify/peek") => (10, 60),
        ("POST", "/auth/invites/accept") => (10, 60),
        ("GET", "/auth/invites/verify") => (10, 60),
        ("POST", "/auth/invites/batch") => (5, 300),
        ("POST", "/auth/invites/import/parse") => (10, 60),
        ("POST", "/auth/mfa/challenge/verify") => (10, 60),
        ("POST", "/auth/mfa/totp/enroll/confirm") => (10, 60),
        ("POST", "/auth/mfa/disable") => (5, 60),
        ("POST", "/auth/mfa/totp/backup-codes/regenerate") => (5, 60),
        ("GET", "/auth/captcha") => (u64::try_from(captcha_per_minute).unwrap_or(0), 60),
        ("POST", "/admin/v1/alerts/scan") => (10, 60),
        _ => return None,
    };
    Some(rule)
}

pub struct RateLimiter {
    sensitive_redis: Option<Rx>,
    default_redis: Option<Rx>,
    #[allow(
        clippy::type_complexity,
        reason = "one-off nested type; a named alias would not clarify it"
    )]
    sensitive_local: Mutex<HashMap<(String, String, String), (u64, Instant)>>,
    default_local: Mutex<HashMap<String, (u64, u64)>>,
}

impl RateLimiter {
    /// `sensitive_url`: `redis_url or slowapi_storage_uri`; `default_uri`: `slowapi_storage_uri or redis_url or memory://`.
    pub fn new(sensitive_url: &str, default_uri: &str) -> Self {
        let open = |url: &str| {
            if url.starts_with("redis://") || url.starts_with("rediss://") {
                Rx::open(url, std::time::Duration::from_millis(250))
                    .map_err(|e| tracing::warn!(error = %e, "ratelimit_redis_init_failed"))
                    .ok()
            } else {
                None
            }
        };
        Self {
            sensitive_redis: open(sensitive_url),
            default_redis: open(default_uri),
            sensitive_local: Mutex::new(HashMap::new()),
            default_local: Mutex::new(HashMap::new()),
        }
    }

    /// `_check`: (allowed, retry_after_seconds).
    pub async fn check_sensitive(
        &self,
        method: &str,
        path: &str,
        ip: &str,
        limit: u64,
        window: u64,
    ) -> (bool, i64) {
        if let Some(redis) = &self.sensitive_redis {
            let key = format!("authrl:{method}:{path}:{ip}");
            let attempt = async {
                let count = redis.incr(&key).await?;
                let ttl = if count == 1 {
                    redis.expire(&key, window as i64).await?;
                    window as i64
                } else {
                    let ttl = redis.ttl(&key).await?;
                    if ttl < 0 {
                        redis.expire(&key, window as i64).await?;
                        window as i64
                    } else {
                        ttl
                    }
                };
                Ok::<(i64, i64), crate::redisx::RxError>((count, ttl))
            }
            .await;
            match attempt {
                Ok((count, ttl)) => {
                    return if count as u64 > limit {
                        (false, ttl.max(1))
                    } else {
                        (true, 0)
                    };
                }
                Err(error) => tracing::warn!(error = %error, "ratelimit_redis_error"),
            }
        }
        self.check_sensitive_inprocess(method, path, ip, limit, window)
    }

    fn check_sensitive_inprocess(
        &self,
        method: &str,
        path: &str,
        ip: &str,
        limit: u64,
        window: u64,
    ) -> (bool, i64) {
        let Ok(mut buckets) = self.sensitive_local.lock() else {
            return (true, 0);
        };
        let now = Instant::now();
        let key = (method.to_owned(), path.to_owned(), ip.to_owned());
        let (mut count, mut start) = buckets.get(&key).copied().unwrap_or((0, now));
        if now.duration_since(start).as_secs() >= window {
            count = 0;
            start = now;
        }
        count += 1;
        buckets.insert(key, (count, start));
        if buckets.len() > MAX_BUCKETS {
            buckets.retain(|_, (_, s)| now.duration_since(*s).as_secs() < MAX_WINDOW);
        }
        if count > limit {
            let remaining = window.saturating_sub(now.duration_since(start).as_secs());
            (false, (remaining as i64).max(1))
        } else {
            (true, 0)
        }
    }

    /// The default limiter: `Some(count)` in the current window, `None` when the store failed (fail open).
    pub async fn hit_default(&self, bucket_key: &str) -> Option<(u64, u64)> {
        let window = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            / DEFAULT_WINDOW_SECONDS;
        if let Some(redis) = &self.default_redis {
            let key = format!("auth-svc:ratelimit:{bucket_key}:{window}");
            return match redis.incr(&key).await {
                Ok(count) => {
                    if count == 1 {
                        let _ = redis.expire(&key, DEFAULT_WINDOW_SECONDS as i64 + 1).await;
                    }
                    Some((count as u64, window))
                }
                Err(_) => None,
            };
        }
        let mut buckets = self.default_local.lock().ok()?;
        if buckets.len() > 4096 {
            buckets.retain(|_, (w, _)| *w == window);
        }
        let entry = buckets.entry(bucket_key.to_owned()).or_insert((window, 0));
        if entry.0 != window {
            *entry = (window, 0);
        }
        entry.1 += 1;
        Some((entry.1, window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_table_numbers() {
        assert_eq!(sensitive_rule("POST", "/auth/login", 20), Some((10, 60)));
        assert_eq!(
            sensitive_rule("POST", "/auth/invites/batch", 20),
            Some((5, 300))
        );
        assert_eq!(sensitive_rule("GET", "/auth/captcha", 7), Some((7, 60)));
        assert_eq!(sensitive_rule("GET", "/auth/login", 20), None);
        assert_eq!(sensitive_rule("POST", "/auth/refresh", 20), Some((30, 60)));
    }

    #[test]
    fn inprocess_window_blocks_after_the_limit() {
        let limiter = RateLimiter::new("", "memory://");
        for _ in 0..3 {
            assert!(
                limiter
                    .check_sensitive_inprocess("POST", "/p", "1.1.1.1", 3, 60)
                    .0
            );
        }
        let (ok, retry) = limiter.check_sensitive_inprocess("POST", "/p", "1.1.1.1", 3, 60);
        assert!(!ok && retry >= 1);
        assert!(
            limiter
                .check_sensitive_inprocess("POST", "/p", "2.2.2.2", 3, 60)
                .0
        );
    }
}
