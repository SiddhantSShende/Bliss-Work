//! Meeting-length governance, a port of `internal/api/meeting_limits.go` and the auth-svc client it uses
//! (`internal/extmail/entitle/authclient.go`: `AuthClient`, `OrgEntitlement`; the rest of `entitle` belongs to external mail and is NOT ported).
//!
//! ```text
//! Free (TRIAL, no access, or anything we cannot verify)  60 minutes
//! Paid (PAID, or an owner-granted COMPLIMENTARY)         180 minutes
//! ```
//!
//! The plan comes from auth-svc's internal entitlement API (`GET /internal/v1/orgs/{id}/entitlement`, `X-Internal-Token`), never from the
//! request or the JWT. If auth-svc cannot be reached the org is treated as free: a paid org is briefly capped at 60 minutes, an unverifiable
//! one is never granted 180. Only NEW meetings and later duration-changing writes are checked; an existing meeting keeps its end time.
//!
//! Where the cap is applied: `POST /channels/{id}/calls`, `POST /meetings`, and `POST /calls/direct` (1:1) when it is scheduled or carries an
//! explicit duration. `GET /meetings/limits` tells the duration picker what is allowed.
//!
//! STATUS: compiled and unit-tested; the auth-svc exchange is tested against a local TCP stand-in only (no real auth-svc).

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::Request;
use axum::response::Response;
use serde::Serialize;

use crate::api::{context, run};
use crate::apierror::ApiError;
use crate::app::AppState;
use crate::calls_api::{DEFAULT_CALL_MINUTES, Schedule};
use crate::config::MeetingLimitsConfig;
use crate::gojson::json_response;

pub const FREE_MEETING_MINUTES: i64 = 60;
pub const PAID_MEETING_MINUTES: i64 = 180;

/// `CodeMeetingDurationExceedsPlan`: the machine-readable label of a refusal; the maximum travels in `details.maxMinutes`.
pub const CODE_MEETING_DURATION_EXCEEDS_PLAN: &str = "meeting_duration_exceeds_plan";

/// `http.Client{Timeout: 3 * time.Second}` of `WithMeetingLimits`.
const AUTH_TIMEOUT: Duration = Duration::from_secs(3);
/// `io.LimitReader(resp.Body, 64<<10)`.
const AUTH_BODY_LIMIT: usize = 64 << 10;
/// The cache is emptied rather than grown past this many orgs.
const CACHE_LIMIT: usize = 10_000;

/// `OrgEntitlement`: auth-svc's answer. `subscription_type` (TRIAL | PAID | COMPLIMENTARY) and `access` are empty/false from an auth-svc
/// that predates them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrgEntitlement {
    pub plan: String,
    pub suspended: bool,
    pub subscription_type: String,
    pub access: bool,
}

/// Why an entitlement could not be read (`ErrOrgGone` and every other failure; the limiter treats all of them as "free").
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthError {
    #[error("org not found")]
    OrgGone,
    #[error("{0}")]
    Failed(String),
}

/// `OrgEntitlement` as Go's `json.Unmarshal` reads it: keys match case-insensitively, `null` leaves the zero value, a value of the
/// wrong type fails the whole decode, unknown keys are ignored. An empty `plan` is "malformed" (the caller checks).
fn parse_entitlement(body: &[u8]) -> Result<OrgEntitlement, AuthError> {
    let malformed = || AuthError::Failed("auth-svc: malformed entitlement reply".to_owned());
    let value: serde_json::Value = serde_json::from_slice(body).map_err(|_| malformed())?;
    let mut out = OrgEntitlement::default();
    match value {
        serde_json::Value::Null => {}
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                match (key.to_lowercase().as_str(), value) {
                    (_, serde_json::Value::Null) => {}
                    ("plan", serde_json::Value::String(text)) => out.plan = text,
                    ("subscriptiontype", serde_json::Value::String(text)) => {
                        out.subscription_type = text;
                    }
                    ("suspended", serde_json::Value::Bool(flag)) => out.suspended = flag,
                    ("access", serde_json::Value::Bool(flag)) => out.access = flag,
                    ("plan" | "subscriptiontype" | "suspended" | "access", _) => {
                        return Err(malformed());
                    }
                    _ => {}
                }
            }
        }
        _ => return Err(malformed()),
    }
    if out.plan.is_empty() {
        return Err(malformed());
    }
    Ok(out)
}

/// `entitle.AuthClient`: reads an org's entitlement from auth-svc's internal API.
#[derive(Clone)]
pub struct AuthClient {
    base_url: String,
    token: String,
    http: reqwest::Client,
}

impl AuthClient {
    pub fn new(base_url: &str, token: &str) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(AUTH_TIMEOUT)
            .build()
            .map_err(|error| format!("auth-svc client: {error}"))?;
        Ok(Self {
            base_url: base_url.to_owned(),
            token: token.to_owned(),
            http,
        })
    }

    /// `Configured`: both the URL and the token are set.
    pub fn configured(&self) -> bool {
        !self.base_url.is_empty() && !self.token.is_empty()
    }

    /// `Get`: fetch the entitlement of one org. 200 -> parsed; 404 -> `OrgGone`; anything else an error.
    pub async fn get(&self, org_id: &str) -> Result<OrgEntitlement, AuthError> {
        let url = format!(
            "{}/internal/v1/orgs/{}/entitlement",
            self.base_url.trim_end_matches('/'),
            path_escape(org_id)
        );
        let mut response = self
            .http
            .get(url)
            .header("X-Internal-Token", &self.token)
            .send()
            .await
            .map_err(|error| AuthError::Failed(format!("auth-svc: {}", error.without_url())))?;
        let status = response.status().as_u16();
        let mut body: Vec<u8> = Vec::new();
        // A body read error is ignored like Go's `body, _ := io.ReadAll(...)`; what was read is what is parsed.
        while let Ok(Some(chunk)) = response.chunk().await {
            let room = AUTH_BODY_LIMIT - body.len();
            body.extend_from_slice(&chunk[..chunk.len().min(room)]);
            if body.len() >= AUTH_BODY_LIMIT {
                break;
            }
        }
        match status {
            200 => parse_entitlement(&body),
            404 => Err(AuthError::OrgGone),
            other => Err(AuthError::Failed(format!("auth-svc: http {other}"))),
        }
    }
}

/// `url.PathEscape`.
fn path_escape(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => out.push(byte as char),
            b'-' | b'_' | b'.' | b'~' | b'$' | b'&' | b'+' | b'=' | b':' | b'@' => {
                out.push(byte as char);
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// `planFetcher`.
pub type PlanFetcher = Arc<
    dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<OrgEntitlement, AuthError>> + Send>>
        + Send
        + Sync,
>;

struct CachedLimit {
    minutes: i64,
    until: Instant,
}

/// `meetingLimiter`: the per-org cap with a short cache.
pub struct MeetingLimiter {
    fetch: Option<PlanFetcher>,
    ttl: Duration,
    now: Arc<dyn Fn() -> Instant + Send + Sync>,
    cache: Mutex<HashMap<String, CachedLimit>>,
}

/// `minutesFor`: maps an entitlement to the cap. Pure, so the policy is testable.
pub fn minutes_for(entitlement: &OrgEntitlement) -> i64 {
    if !entitlement.access || entitlement.suspended {
        return FREE_MEETING_MINUTES;
    }
    match entitlement.subscription_type.as_str() {
        "PAID" | "COMPLIMENTARY" => PAID_MEETING_MINUTES,
        _ => FREE_MEETING_MINUTES,
    }
}

impl MeetingLimiter {
    /// `newMeetingLimiter`.
    pub fn new(fetch: Option<PlanFetcher>, ttl: Duration) -> Self {
        Self::with_clock(fetch, ttl, Arc::new(Instant::now))
    }

    pub fn with_clock(
        fetch: Option<PlanFetcher>,
        ttl: Duration,
        now: Arc<dyn Fn() -> Instant + Send + Sync>,
    ) -> Self {
        Self {
            fetch,
            ttl,
            now,
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// `WithMeetingLimits`: wires the auth-svc lookup; an unconfigured client (no URL or token) leaves every org on the free cap.
    pub fn from_config(config: &MeetingLimitsConfig) -> Result<Self, String> {
        let client = AuthClient::new(&config.auth_url, &config.auth_token)?;
        let fetch: Option<PlanFetcher> = if client.configured() {
            Some(Arc::new(move |org: String| {
                let client = client.clone();
                Box::pin(async move { client.get(&org).await })
            }))
        } else {
            None
        };
        Ok(Self::new(fetch, config.cache_ttl))
    }

    /// `maxMinutes`: the cap for an org. Failures are cached only briefly (a quarter of the TTL) so an auth-svc blip neither hammers it
    /// nor pins a paid org to the free cap for a full interval.
    pub async fn max_minutes(&self, org_id: &str) -> i64 {
        let now = (self.now)();
        {
            let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(cached) = cache.get(org_id)
                && now < cached.until
            {
                return cached.minutes;
            }
        }
        let (mut minutes, mut ttl) = (FREE_MEETING_MINUTES, self.ttl / 4);
        if let Some(fetch) = &self.fetch
            && let Ok(entitlement) = fetch(org_id.to_owned()).await
        {
            (minutes, ttl) = (minutes_for(&entitlement), self.ttl);
        }
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if cache.len() > CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(
            org_id.to_owned(),
            CachedLimit {
                minutes,
                until: now + ttl,
            },
        );
        minutes
    }
}

/// `limitMessage`.
pub fn limit_message(max: i64) -> String {
    if max <= FREE_MEETING_MINUTES {
        format!("Your current plan supports meetings up to {max} minutes.")
    } else {
        format!("Meetings can be scheduled for up to {max} minutes.")
    }
}

/// `capMinutes`: applies a cap to a request's duration. `None` means refused.
///
/// * explicit minutes > max: refused
/// * explicit 0 ("No end time") and "meet now" with no duration: the cap
/// * otherwise unchanged
///
/// `def` is what the caller would otherwise default to (0 for no end).
pub fn cap_minutes(requested: Option<i64>, def: i64, max: i64) -> Option<i64> {
    match requested {
        Some(minutes) if minutes > max => None,
        Some(0) => Some(max),
        None if def == 0 => Some(max),
        Some(minutes) => Some(minutes),
        None => Some(def.min(max)),
    }
}

/// `limitSchedule`: the pure rule behind `applyMeetingLimit`. Rewrites the schedule so the meeting never outlasts `max` minutes (the Go
/// code rewrites `EndsAt`; here the schedule carries minutes and SQL derives the end from the start), `None` for an explicit duration
/// above it.
pub fn limit_schedule(
    max: i64,
    requested: Option<i64>,
    mut schedule: Schedule,
) -> Option<Schedule> {
    // "meet now" names no end unless asked to.
    let def = if schedule.scheduled_at.is_none() {
        0
    } else {
        DEFAULT_CALL_MINUTES
    };
    let minutes = cap_minutes(requested, def, max)?;
    schedule.minutes = i32::try_from(minutes).unwrap_or(i32::MAX);
    Some(schedule)
}

/// `applyMeetingLimit`: enforces the org's cap on a scheduling request; the 400 is returned as the error.
pub async fn apply_meeting_limit(
    state: &AppState,
    org: &uuid::Uuid,
    requested: Option<i64>,
    schedule: Schedule,
) -> Result<Schedule, ApiError> {
    let Some(limiter) = &state.meeting_limits else {
        return Ok(schedule);
    };
    let max = limiter.max_minutes(&org.to_string()).await;
    limit_schedule(max, requested, schedule).ok_or_else(|| {
        ApiError::with_details(
            400,
            CODE_MEETING_DURATION_EXCEEDS_PLAN,
            limit_message(max),
            BTreeMap::from([
                ("maxMinutes", max),
                ("requestedMinutes", requested.unwrap_or_default()),
            ]),
        )
    })
}

/// `GET /api/v1/meetings/limits` (`getMeetingLimits`): what the duration picker offers. Informational only; the write endpoints enforce
/// the same cap. Keys are in the order Go's map encoder writes them (sorted).
pub async fn get_meeting_limits(State(state): State<AppState>, request: Request<Body>) -> Response {
    #[derive(Serialize)]
    struct Limits {
        #[serde(rename = "maxMinutes")]
        max_minutes: i64,
        message: String,
        paid: bool,
    }
    run(async {
        let ctx = context(request).await?;
        let max = match &state.meeting_limits {
            Some(limiter) => limiter.max_minutes(&ctx.org.to_string()).await,
            None => PAID_MEETING_MINUTES,
        };
        Ok(json_response(
            200,
            &Limits {
                max_minutes: max,
                message: limit_message(max),
                paid: max > FREE_MEETING_MINUTES,
            },
        ))
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn entitlement(plan: &str, kind: &str, access: bool, suspended: bool) -> OrgEntitlement {
        OrgEntitlement {
            plan: plan.to_owned(),
            suspended,
            subscription_type: kind.to_owned(),
            access,
        }
    }

    // ── TestMinutesForMapsTheBillingEntitlementToACap ──
    #[test]
    fn minutes_for_maps_the_billing_entitlement_to_a_cap() {
        let cases = [
            (
                "paid with access",
                entitlement("", "PAID", true, false),
                180,
            ),
            (
                "complimentary with access",
                entitlement("", "COMPLIMENTARY", true, false),
                180,
            ),
            (
                "trial is the free tier",
                entitlement("", "TRIAL", true, false),
                60,
            ),
            (
                "paid but lapsed (no access)",
                entitlement("", "PAID", false, false),
                60,
            ),
            (
                "paid but suspended",
                entitlement("", "PAID", true, true),
                60,
            ),
            (
                "retired plan label never grants paid",
                entitlement("enterprise", "", true, false),
                60,
            ),
            (
                "an auth-svc that predates the field",
                entitlement("free", "", false, false),
                60,
            ),
        ];
        for (name, e, want) in cases {
            assert_eq!(minutes_for(&e), want, "{name}");
        }
    }

    /// A schedule as `parse_schedule` would produce it for these inputs (explicit duration wins, even 0; omitted is 60 when scheduled
    /// and 0 for "meet now").
    fn sched(scheduled: bool, duration: Option<i64>) -> Schedule {
        let minutes = match duration {
            Some(minutes) => minutes,
            None if scheduled => DEFAULT_CALL_MINUTES,
            None => 0,
        };
        Schedule {
            scheduled_at: scheduled.then(|| "2030-01-01T00:00:00Z".to_owned()),
            minutes: minutes as i32,
            title: String::new(),
            media: "video".to_owned(),
        }
    }

    /// (name, max, scheduled, duration, ok, want minutes)
    type LimitCase = (&'static str, i64, bool, Option<i64>, bool, i32);

    // ── TestLimitScheduleCapsEveryWayAMeetingGetsItsEnd (same inputs, same expected values) ──
    #[test]
    fn limit_schedule_caps_every_way_a_meeting_gets_its_end() {
        let cases: [LimitCase; 13] = [
            ("free: exactly 60 accepted", 60, true, Some(60), true, 60),
            ("free: 61 refused", 60, true, Some(61), false, 0),
            ("free: 180 refused", 60, true, Some(180), false, 0),
            (
                "paid: exactly 180 accepted",
                180,
                true,
                Some(180),
                true,
                180,
            ),
            ("paid: 181 refused", 180, true, Some(181), false, 0),
            (
                "paid: the old 720 ceiling is gone",
                180,
                true,
                Some(720),
                false,
                0,
            ),
            (
                "scheduled, no duration: the default hour fits",
                60,
                true,
                None,
                true,
                60,
            ),
            (
                "scheduled 'No end time' becomes the cap (free)",
                60,
                true,
                Some(0),
                true,
                60,
            ),
            (
                "scheduled 'No end time' becomes the cap (paid)",
                180,
                true,
                Some(0),
                true,
                180,
            ),
            (
                "shorter than the cap is untouched",
                180,
                true,
                Some(25),
                true,
                25,
            ),
            (
                "meet now, no duration: ends at the cap",
                60,
                false,
                None,
                true,
                60,
            ),
            ("meet now, no duration, paid", 180, false, None, true, 180),
            (
                "meet now with an explicit 0 also gets the cap",
                60,
                false,
                Some(0),
                true,
                60,
            ),
        ];
        for (name, max, scheduled, duration, ok, want) in cases {
            let got = limit_schedule(max, duration, sched(scheduled, duration));
            assert_eq!(got.is_some(), ok, "{name}: ok");
            if let Some(got) = got {
                assert_eq!(
                    got.minutes, want,
                    "{name}: ends after {} min, want {want}",
                    got.minutes
                );
            }
        }
    }

    #[test]
    fn a_default_hour_is_clamped_to_a_cap_below_it() {
        // Not in the Go test table: `min(def, max)` for a cap under the 60-minute default (no such cap exists today).
        assert_eq!(cap_minutes(None, 60, 30), Some(30));
        assert_eq!(cap_minutes(None, 60, 180), Some(60));
    }

    #[test]
    fn limit_schedule_keeps_everything_but_the_end() {
        let mut input = sched(true, Some(30));
        input.title = "Standup".to_owned();
        input.media = "audio".to_owned();
        let out = limit_schedule(60, Some(30), input.clone()).unwrap();
        assert_eq!(
            (out.title, out.media, out.scheduled_at),
            (input.title, input.media, input.scheduled_at)
        );
    }

    // ── TestLimiterFailsClosedToFreeCachesAndRecovers ──
    #[tokio::test]
    async fn limiter_fails_closed_to_free_caches_and_recovers() {
        let base = Instant::now();
        let offset = Arc::new(Mutex::new(Duration::ZERO));
        let reply: Arc<Mutex<Result<OrgEntitlement, AuthError>>> =
            Arc::new(Mutex::new(Err(AuthError::Failed("auth-svc down".into()))));
        let calls = Arc::new(AtomicUsize::new(0));
        let fetch: PlanFetcher = {
            let (reply, calls) = (Arc::clone(&reply), Arc::clone(&calls));
            Arc::new(move |_org| {
                calls.fetch_add(1, Ordering::SeqCst);
                let answer = reply.lock().unwrap().clone();
                Box::pin(async move { answer })
            })
        };
        let clock_offset = Arc::clone(&offset);
        let limiter = MeetingLimiter::with_clock(
            Some(fetch),
            Duration::from_secs(60),
            Arc::new(move || base + *clock_offset.lock().unwrap()),
        );
        let advance = |secs: u64| *offset.lock().unwrap() += Duration::from_secs(secs);
        let set = |value: Result<OrgEntitlement, AuthError>| *reply.lock().unwrap() = value;

        assert_eq!(
            limiter.max_minutes("org").await,
            FREE_MEETING_MINUTES,
            "unreachable auth-svc must read as free"
        );
        // A failure is only remembered briefly, so a paid org is not stuck at 60.
        advance(16);
        set(Ok(entitlement("", "PAID", true, false)));
        assert_eq!(
            limiter.max_minutes("org").await,
            PAID_MEETING_MINUTES,
            "recovered lookup should read as paid"
        );
        let before = calls.load(Ordering::SeqCst);
        limiter.max_minutes("org").await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            before,
            "a fresh answer should be served from the cache"
        );
        // A downgrade is noticed once the cache expires.
        advance(61);
        set(Ok(entitlement("", "TRIAL", true, false)));
        assert_eq!(
            limiter.max_minutes("org").await,
            FREE_MEETING_MINUTES,
            "expired subscription must drop to free"
        );
        // Orgs never share an answer.
        set(Ok(entitlement("", "PAID", true, false)));
        assert_eq!(
            limiter.max_minutes("other-org").await,
            PAID_MEETING_MINUTES,
            "other org"
        );
    }

    #[tokio::test]
    async fn a_failure_is_cached_for_a_quarter_of_the_ttl_only() {
        let base = Instant::now();
        let offset = Arc::new(Mutex::new(Duration::ZERO));
        let calls = Arc::new(AtomicUsize::new(0));
        let fetch: PlanFetcher = {
            let calls = Arc::clone(&calls);
            Arc::new(move |_org| {
                calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Err(AuthError::OrgGone) })
            })
        };
        let clock_offset = Arc::clone(&offset);
        let limiter = MeetingLimiter::with_clock(
            Some(fetch),
            Duration::from_secs(60),
            Arc::new(move || base + *clock_offset.lock().unwrap()),
        );
        limiter.max_minutes("org").await;
        *offset.lock().unwrap() = Duration::from_secs(14);
        limiter.max_minutes("org").await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "inside ttl/4 the failure is served from the cache"
        );
        *offset.lock().unwrap() = Duration::from_secs(15);
        limiter.max_minutes("org").await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "at ttl/4 the lookup is retried"
        );
    }

    #[tokio::test]
    async fn no_fetcher_means_every_org_is_free() {
        let limiter = MeetingLimiter::new(None, Duration::from_secs(60));
        assert_eq!(limiter.max_minutes("org").await, FREE_MEETING_MINUTES);
        // An unconfigured client (no URL or no token) is the same as no fetcher.
        let config = MeetingLimitsConfig {
            auth_url: "http://auth-svc:8001".into(),
            auth_token: String::new(),
            cache_ttl: Duration::from_secs(60),
        };
        let limiter = MeetingLimiter::from_config(&config).unwrap();
        assert!(limiter.fetch.is_none());
        assert_eq!(limiter.max_minutes("org").await, FREE_MEETING_MINUTES);
    }

    // ── TestLimitMessageNamesTheCap ──
    #[test]
    fn limit_message_names_the_cap() {
        assert_eq!(
            limit_message(60),
            "Your current plan supports meetings up to 60 minutes."
        );
        assert_eq!(
            limit_message(180),
            "Meetings can be scheduled for up to 180 minutes."
        );
    }

    #[test]
    fn the_refusal_is_the_documented_envelope() {
        let error = ApiError::with_details(
            400,
            CODE_MEETING_DURATION_EXCEEDS_PLAN,
            limit_message(60),
            BTreeMap::from([("maxMinutes", 60), ("requestedMinutes", 90)]),
        );
        assert_eq!(
            String::from_utf8(error.body_bytes("r1")).unwrap(),
            "{\"error\":{\"code\":\"meeting_duration_exceeds_plan\",\"message\":\"Your current plan supports meetings up to 60 minutes.\",\"requestId\":\"r1\",\"details\":{\"maxMinutes\":60,\"requestedMinutes\":90}}}\n"
        );
    }

    // ── the auth-svc client ──
    #[test]
    fn entitlement_decoding_follows_go_json() {
        let ok = parse_entitlement(
            br#"{"plan":"enterprise","suspended":false,"subscriptionType":"PAID","access":true,"extra":1}"#,
        )
        .unwrap();
        assert_eq!(ok, entitlement("enterprise", "PAID", true, false));
        // Case-insensitive keys and null are Go behaviours.
        let ci =
            parse_entitlement(br#"{"PLAN":"free","SubscriptionType":null,"ACCESS":true}"#).unwrap();
        assert_eq!(ci, entitlement("free", "", true, false));
        // An auth-svc that predates the billing fields still answers a plan.
        assert!(
            parse_entitlement(br#"{"plan":"free","suspended":true}"#)
                .unwrap()
                .suspended
        );
        for bad in [
            &br#"{"suspended":true}"#[..],
            br#"{"plan":""}"#,
            br#"{"plan":1}"#,
            br#"{"plan":"x","access":"yes"}"#,
            br#"[]"#,
            br#"null"#,
            b"not json",
            b"",
        ] {
            assert!(
                parse_entitlement(bad).is_err(),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn path_escape_matches_go_for_ids() {
        assert_eq!(
            path_escape("0d9c1f2e-5a3b-4c7d-8e9f-1a2b3c4d5e6f"),
            "0d9c1f2e-5a3b-4c7d-8e9f-1a2b3c4d5e6f"
        );
        assert_eq!(path_escape("a/b c?"), "a%2Fb%20c%3F");
    }

    /// One-shot HTTP stand-in for auth-svc: answers the first request with `status` and `body`, returns the request head it saw.
    async fn serve_once(
        status: u16,
        body: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut buffer = [0u8; 1024];
            while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut buffer).await.unwrap();
                if read == 0 {
                    break;
                }
                seen.extend_from_slice(&buffer[..read]);
            }
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&seen).into_owned()
        });
        (url, handle)
    }

    #[tokio::test]
    async fn auth_client_sends_the_internal_token_and_reads_a_200() {
        let (url, seen) = serve_once(
            200,
            r#"{"plan":"enterprise","suspended":false,"subscriptionType":"PAID","access":true}"#,
        )
        .await;
        let client = AuthClient::new(&format!("{url}/"), "tok").unwrap();
        assert!(client.configured());
        let got = client.get("org-1").await.unwrap();
        assert_eq!(got, entitlement("enterprise", "PAID", true, false));
        let head = seen.await.unwrap().to_lowercase();
        assert!(
            head.starts_with("get /internal/v1/orgs/org-1/entitlement http/1.1"),
            "{head}"
        );
        assert!(head.contains("x-internal-token: tok"), "{head}");
    }

    #[tokio::test]
    async fn auth_client_maps_404_other_statuses_and_garbage() {
        let (url, _seen) = serve_once(404, "{}").await;
        let client = AuthClient::new(&url, "tok").unwrap();
        assert_eq!(client.get("o").await, Err(AuthError::OrgGone));
        let (url, _seen) = serve_once(503, "{}").await;
        let client = AuthClient::new(&url, "tok").unwrap();
        assert_eq!(
            client.get("o").await,
            Err(AuthError::Failed("auth-svc: http 503".into()))
        );
        let (url, _seen) = serve_once(200, "<html>").await;
        let client = AuthClient::new(&url, "tok").unwrap();
        assert_eq!(
            client.get("o").await,
            Err(AuthError::Failed(
                "auth-svc: malformed entitlement reply".into()
            ))
        );
    }

    #[tokio::test]
    async fn from_config_end_to_end_reads_paid_from_the_stand_in() {
        let (url, _seen) = serve_once(
            200,
            r#"{"plan":"free","subscriptionType":"COMPLIMENTARY","access":true}"#,
        )
        .await;
        let config = MeetingLimitsConfig {
            auth_url: url,
            auth_token: "tok".into(),
            cache_ttl: Duration::from_secs(60),
        };
        let limiter = MeetingLimiter::from_config(&config).unwrap();
        assert_eq!(limiter.max_minutes("org").await, PAID_MEETING_MINUTES);
    }
}
