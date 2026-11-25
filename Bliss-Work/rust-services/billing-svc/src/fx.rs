//! Live FX rates, USD-based (port of `app/fx.py`).
//!
//! Provider `open.er-api.com` (`GET https://open.er-api.com/v6/latest/USD`, no key). Fails LOUDLY
//! ([`Fail::Fx`]) on any network error, non-2xx, non-"success" result, missing rates, or a missing / non-positive
//! rate: there is deliberately NO fallback rate (a wrong rate misprices real money). Legacy lets
//! `FxUnavailableError` escape as an unhandled exception, so the client sees `500 internal_error`; so does this.
//!
//! Cache: DB table `fx_rate_cache` keyed `(currency_pair = "USD<CCY>", source)`; TTL from
//! `billing_pricing['fx_rate_cache_ttl_seconds']` (default 3600); plus a process-local copy of the last
//! rate per currency. A fresh fetch is written to the DB inside the CALLER's transaction (committed or rolled
//! back with it, as in legacy).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use bliss_db::Tx;
use reqwest::Client;
use serde_json::Value;

use crate::error::{Fail, Res};
use crate::pyval::{number_as_float, number_as_int};
use crate::store::catalog;
use crate::timeutil::UtcTime;

pub const FX_PROVIDER: &str = "open.er-api.com";
pub const FX_BASE_URL: &str = "https://open.er-api.com/v6/latest/USD";
const DEFAULT_TTL_SECONDS: i64 = 3600;
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Fx {
    http: Client,
    url: String,
    memory: Mutex<HashMap<String, (f64, UtcTime)>>,
}

impl Default for Fx {
    fn default() -> Self {
        Self::new()
    }
}

impl Fx {
    pub fn new() -> Self {
        Self::with_url(FX_BASE_URL)
    }

    pub fn with_url(url: &str) -> Self {
        let http = Client::builder()
            .timeout(FETCH_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            http,
            url: url.to_owned(),
            memory: Mutex::new(HashMap::new()),
        }
    }

    async fn ttl_seconds(tx: &mut Tx) -> Res<i64> {
        let value = catalog::pricing_value(tx, "fx_rate_cache_ttl_seconds").await?;
        Ok(value
            .as_ref()
            .and_then(number_as_int)
            .unwrap_or(DEFAULT_TTL_SECONDS))
    }

    fn memory_get(&self, currency: &str) -> Option<(f64, UtcTime)> {
        self.memory
            .lock()
            .ok()
            .and_then(|m| m.get(currency).copied())
    }

    fn memory_put(&self, currency: &str, rate: f64, at: UtcTime) {
        if let Ok(mut m) = self.memory.lock() {
            m.insert(currency.to_owned(), (rate, at));
        }
    }

    async fn fetch_live(&self) -> Res<serde_json::Map<String, Value>> {
        let response = self
            .http
            .get(&self.url)
            .send()
            .await
            .map_err(|e| Fail::Fx(format!("fx provider request failed: {e}")))?;
        if !response.status().is_success() {
            return Err(Fail::Fx(format!(
                "fx provider request failed: HTTP {}",
                response.status().as_u16()
            )));
        }
        let data: Value = response
            .json()
            .await
            .map_err(|e| Fail::Fx(format!("fx provider returned an unreadable body: {e}")))?;
        let result = data.get("result").cloned().unwrap_or(Value::Null);
        if result != Value::String("success".to_owned()) {
            return Err(Fail::Fx(format!(
                "fx provider returned non-success result: {}",
                crate::pyval::py_str(&result)
            )));
        }
        match data.get("rates") {
            Some(Value::Object(rates)) if !rates.is_empty() => Ok(rates.clone()),
            _ => Err(Fail::Fx("fx provider response missing rates".to_owned())),
        }
    }

    /// `(rate, source, fetched_at)` for 1 USD -> `target_currency`.
    pub async fn get_usd_rate(
        &self,
        tx: &mut Tx,
        target_currency: &str,
    ) -> Res<(f64, String, UtcTime)> {
        let currency = target_currency.trim().to_uppercase();
        let ttl = Self::ttl_seconds(tx).await?;
        let now = UtcTime::now();
        let age_seconds = |at: UtcTime| (now.micros() - at.micros()) as f64 / 1_000_000.0;

        if let Some((rate, fetched_at)) = self.memory_get(&currency)
            && age_seconds(fetched_at) < ttl as f64
        {
            return Ok((rate, FX_PROVIDER.to_owned(), fetched_at));
        }

        let pair = format!("USD{currency}");
        if let Some((rate_text, fetched_at)) = catalog::fx_cache_get(tx, &pair, FX_PROVIDER).await?
        {
            let rate: f64 = rate_text
                .parse()
                .map_err(|_| Fail::Fx("cached fx rate is not a number".to_owned()))?;
            if age_seconds(fetched_at) < ttl as f64 {
                self.memory_put(&currency, rate, fetched_at);
                return Ok((rate, FX_PROVIDER.to_owned(), fetched_at));
            }
        }

        let rates = self.fetch_live().await?;
        let rate = rates
            .get(&currency)
            .and_then(number_as_float)
            .filter(|r| *r > 0.0)
            .ok_or_else(|| Fail::Fx(format!("fx provider has no usable rate for {currency}")))?;

        catalog::fx_cache_put(
            tx,
            &pair,
            FX_PROVIDER,
            &bliss_observability::python_float_repr(rate),
            now,
        )
        .await?;
        self.memory_put(&currency, rate, now);
        Ok((rate, FX_PROVIDER.to_owned(), now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_process_cache_round_trips_per_currency() {
        let fx = Fx::new();
        let at = UtcTime::from_ymd(2026, 11, 23);
        assert!(fx.memory_get("INR").is_none());
        fx.memory_put("INR", 89.1, at);
        assert_eq!(fx.memory_get("INR"), Some((89.1, at)));
        assert!(fx.memory_get("EUR").is_none());
    }
}
