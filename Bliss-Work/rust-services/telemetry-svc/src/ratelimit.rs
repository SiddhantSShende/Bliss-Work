//! Rate limits of the legacy service (`app/rate_limit.py`, slowapi), reproduced by numbers and scope, NOT by
//! bucket text (owner decision D-06 is open; this is the legacy behaviour, which is the conservative default).
//!
//! LEGACY BEHAVIOUR (read from `rate_limit.py`, `main.py`, `routes/*.py`; slowapi itself is not in the repository):
//! * `default_limits=["600/minute"]`, applied by `SlowAPIMiddleware` to every matched route that has no limit of its
//!   own: `/healthz`, `/readyz`, `/metrics`, `GET|PUT /telemetry/settings`, `/telemetry/members*`,
//!   `/telemetry/org/summary`. This check runs BEFORE authentication and body validation, so an over-limit caller
//!   gets 429 first.
//! * per-route decorators (they replace the default for their route, `override_defaults=True` being the slowapi
//!   default): `POST /telemetry/beacon` 120/minute, `POST /telemetry/intervals` 60/minute, `GET /telemetry/export`
//!   10/minute. A decorator checks INSIDE the endpoint, i.e. after the dependency (401) and request validation (422),
//!   and before the handler body (so before `_range`'s 400 and the `org_admin` 403 on export).
//! * key: `user:<id>` when `PrincipalMiddleware` verified a bearer token, else `ip:<client ip>` where the client IP skips
//!   `TRUSTED_PROXY_HOPS` entries (default 1) from the RIGHT of `X-Forwarded-For`, else the socket peer, else `unknown`.
//! * scope: slowapi evaluates each limit under the route's own key, so budgets are per route and per key (a caller's 600
//!   on one route does not consume another's). [assumption from slowapi's documented per-endpoint scoping; confirm in
//!   the differential run on a disposable Redis]
//! * storage: `SLOWAPI_STORAGE_URI`, else `REDIS_URL`, else `memory://` (per replica); `swallow_errors=True`, so a store
//!   failure FAILS OPEN.
//! * 429: `{"error":{"code":"rate_limited","message":"too many requests","requestId":<INBOUND x-request-id or "">}}`,
//!   `Retry-After: 60`, `X-Request-Id`. Successful responses carry `X-RateLimit-Limit|Remaining|Reset`
//!   (`headers_enabled=True`); slowapi also stamps `Retry-After` on 2xx, which is NOT reproduced (same deviation as
//!   integrations-svc, register item D-I2).
//!
//! BUCKET COMPATIBILITY (D-06, unresolved). This is a fixed-window counter (`INCR` + `EXPIRE` in one script,
//! `bliss_redis::Redis::increment_with_expiry`) under `telemetry-svc:ratelimit:<route>:<key>:<minute>`. slowapi's
//! `limits` library uses different key text and its own window strategy, so a Rust replica and a still-running Python
//! replica count the same caller separately: during a mixed rollout the effective ceiling is the sum of both (up to 2x
//! with one of each; beacon 240/min, intervals 120/min, export 20/min). Options A/B/C are in
//! `docs/migration/rust/OWNER_DECISIONS_REGISTER.md (section "Merged record: D-06 — Rate-limit budgets and bucket compatibility (task-svc first)")`; nothing here chooses between them.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use bliss_redis::Redis;

pub const DEFAULT_PER_MINUTE: u64 = 600;
pub const BEACON_PER_MINUTE: u64 = 120;
pub const INTERVALS_PER_MINUTE: u64 = 60;
pub const EXPORT_PER_MINUTE: u64 = 10;
pub const WINDOW_SECONDS: u64 = 60;
const LOCAL_CAPACITY: usize = 4096;

/// How a matched route is limited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// The 600/minute default, enforced by the middleware before authentication.
    Default,
    /// A route budget, enforced by the handler after authentication and validation (the slowapi decorator).
    Route(u64),
}

/// The legacy route table: `None` means "not a matched route" (404/405), which slowapi never limits.
pub fn policy_for(method: &str, template: &str) -> Option<Policy> {
    match (method, template) {
        ("POST", "/telemetry/beacon") => Some(Policy::Route(BEACON_PER_MINUTE)),
        ("POST", "/telemetry/intervals") => Some(Policy::Route(INTERVALS_PER_MINUTE)),
        ("GET", "/telemetry/export") => Some(Policy::Route(EXPORT_PER_MINUTE)),
        (
            "GET",
            "/healthz" | "/readyz" | "/metrics" | "/telemetry/settings" | "/telemetry/members",
        )
        | ("PUT", "/telemetry/settings")
        | ("GET", "/telemetry/org/summary")
        | (
            "GET",
            "/telemetry/members/{user_id}/summary"
            | "/telemetry/members/{user_id}/timeline"
            | "/telemetry/members/{user_id}/sessions",
        ) => Some(Policy::Default),
        _ => None,
    }
}

/// The outcome of one hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub limit: u64,
    pub remaining: u64,
    /// Unix seconds at which the window ends.
    pub reset: u64,
    pub exceeded: bool,
}

tokio::task_local! {
    /// The decision made for the current request (by the middleware or by a handler), read back by the outer
    /// middleware to stamp headers or to render the canonical 429.
    static DECISION: Cell<Option<Decision>>;
}

/// Run `future` with an empty decision slot; returns its output and the decision recorded meanwhile.
pub async fn scope<F: std::future::Future>(future: F) -> (F::Output, Option<Decision>) {
    DECISION
        .scope(Cell::new(None), async {
            let output = future.await;
            let decision = DECISION.try_with(Cell::get).ok().flatten();
            (output, decision)
        })
        .await
}

fn record(decision: Decision) {
    let _ = DECISION.try_with(|slot| slot.set(Some(decision)));
}

#[derive(Clone)]
pub struct RateLimiter {
    redis: Option<Arc<Redis>>,
    local: Arc<Mutex<HashMap<String, (u64, u64)>>>,
    trusted_proxy_hops: usize,
}

impl RateLimiter {
    pub fn new(redis: Option<Arc<Redis>>, trusted_proxy_hops: i64) -> Self {
        Self {
            redis,
            local: Arc::new(Mutex::new(HashMap::new())),
            trusted_proxy_hops: usize::try_from(trusted_proxy_hops.max(0)).unwrap_or(0),
        }
    }

    pub fn hops(&self) -> usize {
        self.trusted_proxy_hops
    }

    /// Count one hit for `key` on `scope` (the route) against `limit`. `None` means the store failed: fail open.
    pub async fn hit(
        &self,
        scope: &str,
        key: &str,
        limit: u64,
        now_seconds: u64,
    ) -> Option<Decision> {
        let window = now_seconds / WINDOW_SECONDS;
        let reset = (window + 1) * WINDOW_SECONDS;
        let bucket = format!("telemetry-svc:ratelimit:{scope}:{key}:{window}");
        let count = if let Some(redis) = &self.redis {
            match redis
                .increment_with_expiry(&bucket, WINDOW_SECONDS + 1)
                .await
            {
                Ok(count) => count,
                Err(error) => {
                    tracing::warn!(error = %error, "telemetry rate limit store unavailable; failing open");
                    return None;
                }
            }
        } else {
            let Ok(mut buckets) = self.local.lock() else {
                tracing::warn!("telemetry local rate limiter lock poisoned; failing open");
                return None;
            };
            if buckets.len() > LOCAL_CAPACITY {
                buckets.retain(|_, (stored_window, _)| *stored_window == window);
            }
            if buckets.len() >= LOCAL_CAPACITY && !buckets.contains_key(&bucket) {
                tracing::warn!("telemetry local rate limiter capacity reached; failing open");
                return None;
            }
            let entry = buckets.entry(bucket).or_insert((window, 0));
            entry.1 = entry.1.saturating_add(1);
            entry.1
        };
        Some(Decision {
            limit,
            remaining: limit.saturating_sub(count),
            reset,
            exceeded: count > limit,
        })
    }

    /// The default budget (middleware). Records the decision for the outer middleware.
    pub async fn check_default(
        &self,
        scope: &str,
        key: &str,
        now_seconds: u64,
    ) -> Option<Decision> {
        let decision = self.hit(scope, key, DEFAULT_PER_MINUTE, now_seconds).await;
        if let Some(decision) = decision {
            record(decision);
        }
        decision
    }

    /// A route budget (handler, after authentication and validation). `Err(())` means over the limit; the caller
    /// returns a 429 placeholder and the outer middleware renders the canonical body.
    #[allow(
        clippy::result_unit_err,
        reason = "the unit error is a deliberate reject signal; callers only branch on it"
    )]
    pub async fn check_route(
        &self,
        scope: &str,
        user_id: &str,
        limit: u64,
        now_seconds: u64,
    ) -> Result<(), ()> {
        let key = format!("user:{user_id}");
        match self.hit(scope, &key, limit, now_seconds).await {
            Some(decision) => {
                record(decision);
                if decision.exceeded { Err(()) } else { Ok(()) }
            }
            None => Ok(()),
        }
    }
}

/// `client_ip.rate_limit_key` for an unverified caller: skip `hops` entries from the right of `X-Forwarded-For`,
/// falling back to the peer (the fail-safe, narrower direction) and then to `unknown`.
pub fn ip_key(forwarded: Option<&str>, peer: Option<&str>, hops: usize) -> String {
    if hops > 0
        && let Some(header) = forwarded
    {
        let parts: Vec<&str> = header
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() >= hops {
            let candidate = parts[parts.len() - hops];
            if !candidate.is_empty() {
                return format!("ip:{candidate}");
            }
        }
    }
    format!(
        "ip:{}",
        peer.filter(|peer| !peer.is_empty()).unwrap_or("unknown")
    )
}

/// The key of a request: the verified user, else the caller IP.
pub fn key_for(
    user_id: Option<&str>,
    forwarded: Option<&str>,
    peer: Option<&str>,
    hops: usize,
) -> String {
    match user_id.filter(|id| !id.is_empty()) {
        Some(id) => format!("user:{id}"),
        None => ip_key(forwarded, peer, hops),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn the_route_table_reproduces_the_legacy_budgets() {
        assert_eq!(
            policy_for("POST", "/telemetry/beacon"),
            Some(Policy::Route(120))
        );
        assert_eq!(
            policy_for("POST", "/telemetry/intervals"),
            Some(Policy::Route(60))
        );
        assert_eq!(
            policy_for("GET", "/telemetry/export"),
            Some(Policy::Route(10))
        );
        for (method, path) in [
            ("GET", "/healthz"),
            ("GET", "/readyz"),
            ("GET", "/metrics"),
            ("GET", "/telemetry/settings"),
            ("PUT", "/telemetry/settings"),
            ("GET", "/telemetry/members"),
            ("GET", "/telemetry/org/summary"),
            ("GET", "/telemetry/members/{user_id}/timeline"),
        ] {
            assert_eq!(
                policy_for(method, path),
                Some(Policy::Default),
                "{method} {path}"
            );
        }
        // A wrong method on a known path or an unknown path is never limited (slowapi needs a FULL route match).
        assert_eq!(policy_for("DELETE", "/telemetry/settings"), None);
        assert_eq!(policy_for("GET", "/telemetry/beacon"), None);
        assert_eq!(policy_for("GET", "/nope"), None);
    }

    #[test]
    fn the_client_ip_skips_trusted_hops_from_the_right() {
        assert_eq!(
            ip_key(Some("1.1.1.1, 2.2.2.2"), Some("9.9.9.9"), 1),
            "ip:2.2.2.2"
        );
        assert_eq!(
            ip_key(Some("1.1.1.1, 2.2.2.2"), Some("9.9.9.9"), 2),
            "ip:1.1.1.1"
        );
        assert_eq!(
            ip_key(Some("1.1.1.1"), Some("9.9.9.9"), 2),
            "ip:9.9.9.9",
            "too few entries: the peer"
        );
        assert_eq!(
            ip_key(Some("1.1.1.1"), Some("9.9.9.9"), 0),
            "ip:9.9.9.9",
            "zero hops trusts no header"
        );
        assert_eq!(ip_key(None, None, 1), "ip:unknown");
        assert_eq!(ip_key(Some(" , "), Some("9.9.9.9"), 1), "ip:9.9.9.9");
    }

    #[test]
    fn a_verified_user_is_keyed_by_user() {
        assert_eq!(key_for(Some("u1"), Some("1.1.1.1"), None, 1), "user:u1");
        assert_eq!(key_for(None, Some("1.1.1.1"), None, 1), "ip:1.1.1.1");
        assert_eq!(key_for(Some(""), None, Some("5.5.5.5"), 1), "ip:5.5.5.5");
    }

    #[tokio::test]
    async fn a_fixed_window_counts_per_route_and_key_and_resets() {
        let limiter = RateLimiter::new(None, 1);
        for _ in 0..10 {
            let decision = limiter
                .hit("post:/telemetry/beacon", "user:a", 10, 120)
                .await
                .unwrap();
            assert!(!decision.exceeded);
        }
        let over = limiter
            .hit("post:/telemetry/beacon", "user:a", 10, 125)
            .await
            .unwrap();
        assert!(over.exceeded);
        assert_eq!((over.limit, over.remaining, over.reset), (10, 0, 180));
        assert!(
            !limiter
                .hit("post:/telemetry/beacon", "user:b", 10, 125)
                .await
                .unwrap()
                .exceeded,
            "per key"
        );
        assert!(
            !limiter
                .hit("get:/telemetry/export", "user:a", 10, 125)
                .await
                .unwrap()
                .exceeded,
            "per route"
        );
        assert!(
            !limiter
                .hit("post:/telemetry/beacon", "user:a", 10, 180)
                .await
                .unwrap()
                .exceeded,
            "next minute"
        );
    }

    #[tokio::test]
    async fn a_route_budget_is_enforced_and_recorded() {
        let limiter = RateLimiter::new(None, 1);
        let (outcome, decision) = scope(async {
            let mut results = Vec::new();
            for _ in 0..3 {
                results.push(
                    limiter
                        .check_route("get:/telemetry/export", "u", 2, 60)
                        .await,
                );
            }
            results
        })
        .await;
        assert_eq!(outcome, [Ok(()), Ok(()), Err(())]);
        assert!(
            decision.unwrap().exceeded,
            "the last decision is what the middleware sees"
        );
    }

    #[tokio::test]
    #[ignore = "requires isolated throwaway Redis; use tests/run-redis-tests.sh"]
    async fn interval_rate_limit_is_shared_across_redis_backed_instances() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let url = std::env::var("BLISS_TEST_TELEMETRY_REDIS")
            .expect("BLISS_TEST_TELEMETRY_REDIS must name an isolated Redis");
        assert!(
            url.contains("telemetry-redis-test"),
            "Redis DSN must name an isolated test host"
        );
        let redis =
            Arc::new(Redis::open(bliss_redis::RedisConfig::guard(url)).expect("valid Redis URL"));
        let a = RateLimiter::new(Some(redis.clone()), 1);
        let b = RateLimiter::new(Some(redis.clone()), 1);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_secs();
        let user = format!("user:ratelimit-test-{now}");
        let scope = "post:/telemetry/intervals";
        for _ in 0..INTERVALS_PER_MINUTE {
            assert!(
                !a.hit(scope, &user, INTERVALS_PER_MINUTE, now)
                    .await
                    .expect("redis")
                    .exceeded
            );
        }
        assert!(
            b.hit(scope, &user, INTERVALS_PER_MINUTE, now)
                .await
                .expect("redis")
                .exceeded,
            "shared bucket"
        );
        assert!(
            !b.hit(scope, "user:other", INTERVALS_PER_MINUTE, now)
                .await
                .expect("redis")
                .exceeded
        );
        redis
            .del(&format!(
                "telemetry-svc:ratelimit:{scope}:{user}:{}",
                now / WINDOW_SECONDS
            ))
            .await
            .expect("remove test bucket");
    }
}
