//! Razorpay client, checkout-signature and webhook-signature verification. Port of
//! `services/billing-svc/app/razorpay.py` (read its docstring for the provider-contract caveats: the automatic
//! capture hedge and the `receipt` filter are NOT verified against a live account and remain staging gates).
//!
//! * `POST /orders` (Basic auth key_id:key_secret) with BOTH `payment_capture: true` and `payment.capture =
//!   "automatic"`; `GET /orders?receipt=`; `GET /payments/{id}`; `GET /orders/{id}/payments`.
//! * Every outbound call first checks `settings.razorpay_ready()` and fails with [`RzError::Disabled`].
//! * Checkout signature: hex HMAC-SHA256 of `order_id|payment_id` keyed with the key secret.
//!   Webhook signature: hex HMAC-SHA256 of the RAW body keyed with the webhook secret. Both compare the hex
//!   strings in constant time and fail closed when the secret (or any input) is empty.
//! * Transport errors keep httpx's split: a connect failure (request never left) vs anything else (ambiguous).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::time::Duration;

use hmac::{Hmac, Mac};
use reqwest::Client;
use serde_json::{Value, json};
use sha2::Sha256;

use crate::config::Settings;

pub const BASE_URL: &str = "https://api.razorpay.com/v1";
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RzError {
    /// `RazorpayDisabledError`.
    #[error("Razorpay is not enabled/configured")]
    Disabled,
    /// `RazorpayApiError(status_code, body)`: any HTTP status >= 400.
    #[error("razorpay API error {status}: {}", .body.chars().take(500).collect::<String>())]
    Api { status: u16, body: String },
    /// `httpx.ConnectError`: the request never reached Razorpay.
    #[error("connect error: {0}")]
    Connect(String),
    /// Any other `httpx.HTTPError` (timeouts, read errors): the outcome at Razorpay is unknown.
    #[error("transport error: {0}")]
    Transport(String),
    /// The response body was not the JSON legacy expects (`resp.json()` raising `ValueError`).
    #[error("invalid response: {0}")]
    Decode(String),
}

impl RzError {
    /// `isinstance(exc, httpx.HTTPError)`.
    pub fn is_httpx_error(&self) -> bool {
        matches!(self, Self::Connect(_) | Self::Transport(_))
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// `hmac.compare_digest` over two strings: constant time for equal lengths, false for different lengths.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn hmac_hex(key: &[u8], message: &[u8]) -> Option<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).ok()?;
    mac.update(message);
    Some(hex(&mac.finalize().into_bytes()))
}

#[derive(Clone)]
pub struct Razorpay {
    settings: Arc<Settings>,
    http: Client,
    base_url: String,
}

impl Razorpay {
    pub fn new(settings: Arc<Settings>) -> Self {
        Self::with_base_url(settings, BASE_URL)
    }

    /// Tests point this at a local listener; production always uses [`BASE_URL`].
    pub fn with_base_url(settings: Arc<Settings>, base_url: &str) -> Self {
        let http = Client::builder()
            .connect_timeout(TIMEOUT)
            .read_timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            settings,
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
        }
    }

    pub fn ready(&self) -> bool {
        self.settings.razorpay_ready()
    }

    fn require_ready(&self) -> Result<(), RzError> {
        if self.ready() {
            Ok(())
        } else {
            Err(RzError::Disabled)
        }
    }

    fn classify(error: &reqwest::Error) -> RzError {
        if error.is_connect() && !error.is_timeout() {
            RzError::Connect(error.to_string())
        } else {
            RzError::Transport(error.to_string())
        }
    }

    async fn finish(response: Result<reqwest::Response, reqwest::Error>) -> Result<Value, RzError> {
        let response = response.map_err(|e| Self::classify(&e))?;
        let status = response.status().as_u16();
        let text = response.text().await.map_err(|e| Self::classify(&e))?;
        if status >= 400 {
            return Err(RzError::Api { status, body: text });
        }
        serde_json::from_str::<Value>(&text).map_err(|e| RzError::Decode(e.to_string()))
    }

    /// `create_order`: `amount_paise` is the server-computed INR amount; `receipt` must already be durable.
    pub async fn create_order(
        &self,
        amount_paise: i64,
        receipt: &str,
        notes: Option<Value>,
    ) -> Result<Value, RzError> {
        self.require_ready()?;
        let mut payload = json!({
            "amount": amount_paise,
            "currency": "INR",
            "receipt": receipt,
            "payment_capture": true,
            "payment": {"capture": "automatic"},
        });
        if let (Some(notes), Some(map)) = (notes, payload.as_object_mut()) {
            // `**({"notes": notes} if notes else {})`: an empty dict is omitted.
            let empty = notes.as_object().is_some_and(serde_json::Map::is_empty);
            if !empty {
                map.insert("notes".to_owned(), notes);
            }
        }
        let response = self
            .http
            .post(format!("{}/orders", self.base_url))
            .basic_auth(
                &self.settings.razorpay_key_id,
                Some(&self.settings.razorpay_key_secret),
            )
            .json(&payload)
            .send()
            .await;
        Self::finish(response).await
    }

    /// `find_order_by_receipt`: the first item of `GET /orders?receipt=`, or `None`.
    pub async fn find_order_by_receipt(&self, receipt: &str) -> Result<Option<Value>, RzError> {
        self.require_ready()?;
        let response = self
            .http
            .get(format!("{}/orders", self.base_url))
            .query(&[("receipt", receipt)])
            .basic_auth(
                &self.settings.razorpay_key_id,
                Some(&self.settings.razorpay_key_secret),
            )
            .send()
            .await;
        let body = Self::finish(response).await?;
        // `body.get("items") or []` then `items[0] if items else None`.
        Ok(body
            .get("items")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .cloned())
    }

    pub async fn get_payment(&self, payment_id: &str) -> Result<Value, RzError> {
        self.require_ready()?;
        let response = self
            .http
            .get(format!("{}/payments/{}", self.base_url, payment_id))
            .basic_auth(
                &self.settings.razorpay_key_id,
                Some(&self.settings.razorpay_key_secret),
            )
            .send()
            .await;
        Self::finish(response).await
    }

    pub async fn list_order_payments(&self, order_id: &str) -> Result<Vec<Value>, RzError> {
        self.require_ready()?;
        let response = self
            .http
            .get(format!("{}/orders/{}/payments", self.base_url, order_id))
            .basic_auth(
                &self.settings.razorpay_key_id,
                Some(&self.settings.razorpay_key_secret),
            )
            .send()
            .await;
        let body = Self::finish(response).await?;
        Ok(body
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    /// `verify_checkout_signature`. `order_id` MUST be the one this server stored for the purchase.
    pub fn verify_checkout_signature(
        &self,
        order_id: &str,
        payment_id: &str,
        signature: &str,
    ) -> bool {
        let secret = &self.settings.razorpay_key_secret;
        if secret.is_empty() || order_id.is_empty() || payment_id.is_empty() || signature.is_empty()
        {
            return false;
        }
        let message = format!("{order_id}|{payment_id}");
        match hmac_hex(secret.as_bytes(), message.as_bytes()) {
            Some(expected) => constant_time_eq(&expected, signature),
            None => false,
        }
    }

    /// `verify_webhook_signature`: over the RAW request bytes, never a re-serialised body.
    pub fn verify_webhook_signature(&self, raw_body: &[u8], signature: &str) -> bool {
        let secret = &self.settings.razorpay_webhook_secret;
        if secret.is_empty() || signature.is_empty() {
            return false;
        }
        match hmac_hex(secret.as_bytes(), raw_body) {
            Some(expected) => constant_time_eq(&expected, signature),
            None => false,
        }
    }
}

/// `is_duplicate_receipt_error`: Razorpay rejected `create_order` because the receipt already exists. Narrow on
/// purpose (status 400, `error.field == "receipt"`, description mentions "exist"); anything unparseable is false.
pub fn is_duplicate_receipt_error(status: u16, body: &str) -> bool {
    if status != 400 {
        return false;
    }
    let Ok(parsed) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let Some(error) = parsed.get("error").and_then(Value::as_object) else {
        return false;
    };
    let text = |key: &str| match error.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => bliss_authz::py_str(other),
    };
    let field = text("field").trim().to_lowercase();
    let description = text("description").to_lowercase();
    field == "receipt" && description.contains("exist")
}

#[cfg(test)]
mod tests {
    use super::*;
    use bliss_config::Env;

    fn settings(webhook: &str) -> Arc<Settings> {
        let env = Env::from_pairs([
            ("RAZORPAY_ENABLED", "true"),
            ("RAZORPAY_KEY_ID", "key"),
            ("RAZORPAY_KEY_SECRET", "secret"),
            ("RAZORPAY_WEBHOOK_SECRET", webhook),
        ]);
        Arc::new(Settings::from_env(&env).unwrap())
    }

    #[test]
    fn webhook_signature_is_hex_hmac_of_the_raw_body_and_fails_closed() {
        let rz = Razorpay::new(settings("whsec"));
        let body = br#"{"event":"payment.captured"}"#;
        let sig = hmac_hex(b"whsec", body).unwrap();
        assert!(rz.verify_webhook_signature(body, &sig));
        assert!(!rz.verify_webhook_signature(body, &sig.to_uppercase()));
        assert!(!rz.verify_webhook_signature(b"{ }", &sig));
        assert!(!rz.verify_webhook_signature(body, ""));
        let unset = Razorpay::new(settings(""));
        assert!(!unset.verify_webhook_signature(body, &sig));
    }

    #[test]
    fn checkout_signature_binds_order_and_payment() {
        let rz = Razorpay::new(settings("w"));
        let sig = hmac_hex(b"secret", b"order_1|pay_1").unwrap();
        assert!(rz.verify_checkout_signature("order_1", "pay_1", &sig));
        assert!(!rz.verify_checkout_signature("order_2", "pay_1", &sig));
        assert!(!rz.verify_checkout_signature("", "pay_1", &sig));
    }

    #[test]
    fn duplicate_receipt_detection_is_narrow() {
        let body = r#"{"error":{"code":"BAD_REQUEST_ERROR","description":"Order receipt should be unique; receipt already exists","field":"receipt"}}"#;
        assert!(is_duplicate_receipt_error(400, body));
        assert!(!is_duplicate_receipt_error(500, body));
        assert!(!is_duplicate_receipt_error(400, "not json"));
        let other = r#"{"error":{"description":"receipt is missing","field":"receipt"}}"#;
        assert!(!is_duplicate_receipt_error(400, other));
    }

    #[test]
    fn constant_time_eq_requires_equal_length() {
        assert!(constant_time_eq("ab", "ab"));
        assert!(!constant_time_eq("ab", "abc"));
    }
}
