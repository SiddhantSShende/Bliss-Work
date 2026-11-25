//! Internal client for billing-svc's donation endpoints (`billing/billing_svc_client.py`; `X-Internal-Token`, service to service).
//!
//! billing-svc owns donation records; auth-svc owns the AEIV credentials, the public webhook and the reconciliation job. Everything that crosses
//! between them goes through here, so billing-svc never holds an AEIV secret and no AEIV event is ever applied without being stored first.
//!
//! Failures are typed so callers can choose: [`BillingSvcError::transient`] means "try again later" (unreachable, 5xx, 429, or an auth/config
//! problem an operator must fix); the event inbox and the sync job leave such work queued and never treat it as an answer.

use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::config::Settings;

const PREFIX: &str = "/internal/v1/billing/donations";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BillingSvcError {
    pub status: u16,
    pub code: String,
}

impl BillingSvcError {
    fn new(status: u16, code: &str) -> Self {
        Self {
            status,
            code: code.to_owned(),
        }
    }

    /// `>= 500` or one of 401 / 403 / 408 / 429.
    pub fn transient(&self) -> bool {
        self.status >= 500 || matches!(self.status, 401 | 403 | 408 | 429)
    }
}

impl std::fmt::Display for BillingSvcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "billing_svc_{}_{}", self.status, self.code)
    }
}

impl std::error::Error for BillingSvcError {}

/// Both `BILLING_INTERNAL_BASE` and `BILLING_INTERNAL_TOKEN` are set.
pub fn is_configured(settings: &Settings) -> bool {
    !settings.billing_internal_base.trim().is_empty() && !settings.billing_internal_token.is_empty()
}

async fn call(
    settings: &Settings,
    method: reqwest::Method,
    path: &str,
    params: &[(&str, String)],
    body: Option<&Value>,
) -> Result<Map<String, Value>, BillingSvcError> {
    if !is_configured(settings) {
        return Err(BillingSvcError::new(503, "not_configured"));
    }
    let url = format!(
        "{}{PREFIX}{path}",
        settings.billing_internal_base.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .connect_timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| BillingSvcError::new(503, "unreachable"))?;
    let mut request = client.request(method, url).header(
        bliss_internal_auth::HEADER,
        &settings.billing_internal_token,
    );
    if !params.is_empty() {
        request = request.query(params);
    }
    if let Some(b) = body {
        request = request.json(b);
    }
    let response = request
        .send()
        .await
        .map_err(|_| BillingSvcError::new(503, "unreachable"))?;
    let status = response.status().as_u16();
    if status >= 300 {
        return Err(BillingSvcError::new(status, ""));
    }
    match response.json::<Value>().await {
        Ok(Value::Object(o)) => Ok(o),
        _ => Err(BillingSvcError::new(502, "bad_response")),
    }
}

/// billing-svc's own record of a donation, or `None` if it has none.
pub async fn get_donation(
    settings: &Settings,
    donation_id: &str,
) -> Result<Option<Map<String, Value>>, BillingSvcError> {
    match call(
        settings,
        reqwest::Method::GET,
        &format!("/{donation_id}"),
        &[],
        None,
    )
    .await
    {
        Ok(record) => Ok(Some(record)),
        Err(e) if e.status == 404 => Ok(None),
        Err(e) => Err(e),
    }
}

/// The `donations` of a `/pending` answer: only objects with a truthy `id`.
pub fn pending_items(data: &Map<String, Value>) -> Vec<Value> {
    match data.get("donations") {
        Some(Value::Array(items)) => items
            .iter()
            .filter(|d| d.get("id").is_some_and(bliss_authz::truthy) && d.is_object())
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

pub async fn list_pending(
    settings: &Settings,
    min_age_minutes: i64,
    max_age_days: i64,
    limit: i64,
) -> Result<Vec<Value>, BillingSvcError> {
    let data = call(
        settings,
        reqwest::Method::GET,
        "/pending",
        &[
            ("min_age_minutes", min_age_minutes.to_string()),
            ("max_age_days", max_age_days.to_string()),
            ("limit", limit.to_string()),
        ],
        None,
    )
    .await?;
    Ok(pending_items(&data))
}

/// The JSON body of `POST /apply`: `eventId` / `eventType` only when given.
pub fn apply_body(
    trigger: &str,
    data: &Value,
    event_id: Option<&str>,
    event_type: Option<&str>,
) -> Value {
    let mut body = json!({"trigger": trigger, "data": data});
    if let Some(id) = event_id.filter(|s| !s.is_empty()) {
        body["eventId"] = json!(id);
    }
    if let Some(t) = event_type.filter(|s| !s.is_empty()) {
        body["eventType"] = json!(t);
    }
    body
}

/// Hand an AEIV donation snapshot to billing-svc, which applies it by version under the donation's row lock. Returns billing-svc's outcome word
/// (applied, unchanged, stale, mismatch, orphaned, invalid).
pub async fn apply_snapshot(
    settings: &Settings,
    trigger: &str,
    data: &Value,
    event_id: Option<&str>,
    event_type: Option<&str>,
) -> Result<String, BillingSvcError> {
    let body = apply_body(trigger, data, event_id, event_type);
    let out = call(settings, reqwest::Method::POST, "/apply", &[], Some(&body)).await?;
    match out.get("outcome") {
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Err(BillingSvcError::new(502, "bad_response")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::extract::Query;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    use bliss_config::Env;
    use std::collections::HashMap;

    const TOKEN: &str = "bs-internal-token-0123456789abcdef";

    fn settings(base: &str, token: &str) -> Settings {
        Settings::from_env(&Env::from_pairs([
            ("TB_ENV", "development"),
            ("BILLING_INTERNAL_BASE", base),
            ("BILLING_INTERNAL_TOKEN", token),
        ]))
        .expect("settings")
    }

    fn authed(h: &HeaderMap) -> bool {
        h.get("x-internal-token").and_then(|v| v.to_str().ok()) == Some(TOKEN)
    }

    /// A tiny in-process billing-svc speaking the internal donation contract.
    async fn fake() -> String {
        let app = Router::new()
            .route(
                "/internal/v1/billing/donations/pending",
                get(|h: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                    if !authed(&h) {
                        return (StatusCode::UNAUTHORIZED, axum::Json(json!({})));
                    }
                    (
                        StatusCode::OK,
                        axum::Json(json!({"donations": [{"id": "d1", "echo": q}, "junk", {"noid": 1}, {"id": ""}]})),
                    )
                }),
            )
            .route(
                "/internal/v1/billing/donations/apply",
                post(|h: HeaderMap, axum::Json(b): axum::Json<Value>| async move {
                    if !authed(&h) {
                        return (StatusCode::UNAUTHORIZED, axum::Json(json!({})));
                    }
                    let out = if b["trigger"] == "boom" {
                        json!({"outcome": 5})
                    } else {
                        json!({"outcome": "applied", "seen": b})
                    };
                    (StatusCode::OK, axum::Json(out))
                }),
            )
            .route(
                "/internal/v1/billing/donations/{id}",
                get(|h: HeaderMap, axum::extract::Path(id): axum::extract::Path<String>| async move {
                    if !authed(&h) {
                        return (StatusCode::UNAUTHORIZED, axum::Json(json!({})));
                    }
                    match id.as_str() {
                        "missing" => (StatusCode::NOT_FOUND, axum::Json(json!({}))),
                        "bad" => (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(json!({}))),
                        _ => (StatusCode::OK, axum::Json(json!({"id": id, "provider": "aeiv"}))),
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}/")
    }

    #[test]
    fn transient_means_retry_later_not_an_answer() {
        for s in [401, 403, 408, 429, 500, 502, 503] {
            assert!(BillingSvcError::new(s, "").transient(), "{s}");
        }
        for s in [400, 404, 409, 422] {
            assert!(!BillingSvcError::new(s, "").transient(), "{s}");
        }
        assert_eq!(
            BillingSvcError::new(503, "unreachable").to_string(),
            "billing_svc_503_unreachable"
        );
    }

    #[test]
    fn configured_needs_both_halves() {
        assert!(!is_configured(&settings("", TOKEN)));
        assert!(!is_configured(&settings("  ", TOKEN)));
        assert!(!is_configured(&settings("http://billing-svc:8010", "")));
        assert!(is_configured(&settings("http://billing-svc:8010", TOKEN)));
    }

    #[test]
    fn apply_body_carries_event_fields_only_when_present() {
        let data = json!({"donation_id": "x"});
        assert_eq!(
            apply_body("pull", &data, None, None),
            json!({"trigger": "pull", "data": data})
        );
        assert_eq!(
            apply_body("event", &data, Some("evt_1"), Some("donation.paid")),
            json!({"trigger": "event", "data": data, "eventId": "evt_1", "eventType": "donation.paid"})
        );
    }

    #[tokio::test]
    async fn the_client_speaks_the_internal_contract() {
        let base = fake().await;
        let s = settings(&base, TOKEN);
        let rec = get_donation(&s, "d-1").await.expect("ok").expect("record");
        assert_eq!(rec["id"], "d-1");
        assert_eq!(
            get_donation(&s, "missing").await.expect("404 is None"),
            None
        );
        assert_eq!(get_donation(&s, "bad").await.unwrap_err().status, 500);
        let pending = list_pending(&s, 5, 30, 200).await.expect("pending");
        assert_eq!(pending.len(), 1);
        assert_eq!(
            pending[0]["echo"],
            json!({"min_age_minutes": "5", "max_age_days": "30", "limit": "200"})
        );
        let outcome = apply_snapshot(
            &s,
            "event",
            &json!({"v": 1}),
            Some("evt_1"),
            Some("donation.paid"),
        )
        .await
        .expect("apply");
        assert_eq!(outcome, "applied");
        let err = apply_snapshot(&s, "boom", &json!({}), None, None)
            .await
            .unwrap_err();
        assert_eq!((err.status, err.code.as_str()), (502, "bad_response"));
    }

    #[tokio::test]
    async fn auth_unconfigured_and_unreachable_are_typed_errors() {
        let base = fake().await;
        let wrong = settings(&base, "wrong-token");
        let err = get_donation(&wrong, "d-1").await.unwrap_err();
        assert_eq!(err.status, 401);
        assert!(
            err.transient(),
            "a rejected token is an operator problem, never an answer"
        );
        let none = settings("", "");
        assert_eq!(
            get_donation(&none, "d-1").await.unwrap_err(),
            BillingSvcError::new(503, "not_configured")
        );
        let down = settings("http://127.0.0.1:9/", TOKEN);
        let err = get_donation(&down, "d-1").await.unwrap_err();
        assert_eq!((err.status, err.code.as_str()), (503, "unreachable"));
    }
}
