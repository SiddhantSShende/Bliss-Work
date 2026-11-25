//! Client for auth-svc's internal exemption check (`app/exemptions.py`).
//!
//! Failure policy preserved: if `AUTH_INTERNAL_TOKEN` is empty, auth-svc is unreachable, answers an error, or
//! answers a non-JSON body, the debit is treated as NOT exempt and proceeds (a `exemption_check_degraded`
//! warning is logged). 2 s timeout. `POST {AUTH_INTERNAL_BASE}/internal/v1/admin/exemptions/check` with
//! `X-Internal-Token` and `{workspaceId, userId, moduleKey, featureKey, consume}`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use serde_json::{Value, json};

use crate::config::Settings;
use crate::log_event;

#[derive(Clone)]
pub struct Exemptions {
    settings: Arc<Settings>,
    http: Client,
}

impl Exemptions {
    pub fn new(settings: Arc<Settings>) -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(2))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self { settings, http }
    }

    /// The live exemption (`body["exemption"]`) when one applies, else `None`.
    pub async fn check(
        &self,
        workspace_id: &str,
        user_id: Option<&str>,
        module_key: Option<&str>,
        feature_key: Option<&str>,
        consume: bool,
    ) -> Option<Value> {
        if self.settings.auth_internal_token.is_empty() {
            return None;
        }
        let url = format!(
            "{}/internal/v1/admin/exemptions/check",
            self.settings.auth_internal_base.trim_end_matches('/')
        );
        let response = self
            .http
            .post(url)
            .header("X-Internal-Token", &self.settings.auth_internal_token)
            .json(&json!({
                "workspaceId": workspace_id,
                "userId": user_id,
                "moduleKey": module_key,
                "featureKey": feature_key,
                "consume": consume,
            }))
            .send()
            .await;
        let response = match response {
            Ok(r) => r,
            Err(error) => {
                log_event!(
                    warn,
                    "exemption_check_degraded",
                    reason = error_kind(&error)
                );
                return None;
            }
        };
        let status = response.status().as_u16();
        if status == 401 {
            log_event!(
                warn,
                "exemption_check_degraded",
                reason = "internal token rejected"
            );
            return None;
        }
        if status >= 400 {
            log_event!(
                warn,
                "exemption_check_degraded",
                reason = "auth-svc returned an error",
                status_code = status
            );
            return None;
        }
        let body: Value = match response.json().await {
            Ok(v) => v,
            Err(_) => {
                log_event!(warn, "exemption_check_degraded", reason = "JSONDecodeError");
                return None;
            }
        };
        if body.get("exempt").is_some_and(bliss_authz::truthy) {
            // `body.get("exemption")` (None when absent).
            body.get("exemption").cloned().filter(|v| !v.is_null())
        } else {
            None
        }
    }
}

fn error_kind(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "TimeoutException"
    } else if error.is_connect() {
        "ConnectError"
    } else {
        "HTTPError"
    }
}
