//! Response DTOs and request models (`app/schemas.py`).
//!
//! Responses serialise every field, `null`s included, in declaration order with the legacy camelCase names
//! (FastAPI `response_model`, no `exclude_none`). Requests are parsed with pydantic-v2-compatible validation
//! (see `validate`): every failing field is reported, in declaration order, in ONE 422.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_error::{FieldError, Loc};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::dec::Dec;
use crate::timeutil::{civil_from_days, days_from_civil, days_in_month};
use crate::validate::{
    IntBounds, RawBody, body_object, opt_bool, opt_int, opt_string, req_any, req_decimal, req_int,
    req_string, value_error,
};

// ---------------------------------------------------------------------------------------------- responses

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BalanceResponse {
    pub org_id: String,
    pub balance: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconcileResponse {
    pub org_id: String,
    pub stored_balance: i64,
    pub computed_balance: i64,
    pub matches: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerEntryDto {
    pub id: String,
    pub delta: i64,
    pub balance_after: i64,
    pub reason: String,
    pub reference_type: Option<String>,
    pub reference_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageDto {
    pub id: String,
    pub name: String,
    pub credits: i64,
    pub price_cents: i64,
    pub currency: String,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PricingEntryDto {
    pub key: String,
    pub value: Value,
    pub updated_at: String,
    pub updated_by: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteResponse {
    pub credits: i64,
    pub base_usd: String,
    pub base_inr: String,
    pub gst_inr: String,
    pub total_payable_inr: String,
    pub display_currency: Option<String>,
    pub display_currency_amount: Option<String>,
    pub fx_rate: String,
    pub fx_source: String,
    pub min_credits: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PurchaseResponse {
    pub id: String,
    pub status: String,
    pub credits: i64,
    pub base_inr_cents: i64,
    pub gst_inr_cents: i64,
    pub total_payable_inr_cents: i64,
    pub display_currency: Option<String>,
    pub display_currency_amount: Option<String>,
    pub gateway_order_id: Option<String>,
    pub razorpay_key_id: Option<String>,
    pub gateway_enabled: bool,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DonationResponse {
    pub id: String,
    /// pending | completed | refunded | partially_refunded | disputed (| failed: rows of the earlier
    /// direct-Razorpay flow only; AEIV announces no failure).
    pub status: String,
    pub amount_usd: String,
    pub amount_minor: i64,
    pub currency: String,
    pub amount_refunded_minor: i64,
    pub aeiv_reference: Option<String>,
    pub transaction_reference: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
    pub updated_at: String,
    /// `aeiv` for donations paid on AEIV's hosted checkout; `razorpay` for the earlier direct flow.
    pub provider: String,
}

// ----------------------------------------------------------------------------------------------- requests

/// `QuoteRequest` and `InitiatePurchaseRequest` (identical fields).
#[derive(Debug, Clone, PartialEq)]
pub struct CreditsRequest {
    pub credits: i64,
    pub display_currency: Option<String>,
}

impl CreditsRequest {
    pub fn parse(raw: &RawBody) -> Result<Self, Vec<FieldError>> {
        let map = body_object(raw).map_err(|e| vec![e])?;
        let mut errors = Vec::new();
        let credits = req_int("body", map, "credits", IntBounds::gt_le(0, 1_000_000))
            .map_err(|e| errors.push(e))
            .ok();
        let display_currency = opt_string("body", map, "displayCurrency", None, Some(8))
            .map_err(|e| errors.push(e))
            .ok()
            .flatten();
        match (credits, errors.is_empty()) {
            (Some(credits), true) => Ok(Self {
                credits,
                display_currency,
            }),
            _ => Err(errors),
        }
    }
}

/// `ConfirmPurchaseRequest` (purchases only; donations have no confirm route any more).
#[derive(Debug, Clone, PartialEq)]
pub struct ConfirmRequest {
    pub razorpay_order_id: String,
    pub razorpay_payment_id: String,
    pub razorpay_signature: String,
}

impl ConfirmRequest {
    pub fn parse(raw: &RawBody) -> Result<Self, Vec<FieldError>> {
        let map = body_object(raw).map_err(|e| vec![e])?;
        let mut errors = Vec::new();
        let mut get = |field: &str| {
            req_string("body", map, field, None, None)
                .map_err(|e| errors.push(e))
                .ok()
        };
        let order = get("razorpayOrderId");
        let payment = get("razorpayPaymentId");
        let signature = get("razorpaySignature");
        match (order, payment, signature) {
            (Some(o), Some(p), Some(s)) if errors.is_empty() => Ok(Self {
                razorpay_order_id: o,
                razorpay_payment_id: p,
                razorpay_signature: s,
            }),
            _ => Err(errors),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreatePackageRequest {
    pub name: String,
    pub credits: i64,
    pub price_cents: i64,
    pub currency: String,
}

impl CreatePackageRequest {
    pub fn parse(raw: &RawBody) -> Result<Self, Vec<FieldError>> {
        let map = body_object(raw).map_err(|e| vec![e])?;
        let mut errors = Vec::new();
        let name = req_string("body", map, "name", Some(1), Some(200))
            .map_err(|e| errors.push(e))
            .ok();
        let credits = req_int("body", map, "credits", IntBounds::gt_le(0, 1_000_000))
            .map_err(|e| errors.push(e))
            .ok();
        let price = req_int("body", map, "priceCents", IntBounds::ge_le(0, 100_000_000))
            .map_err(|e| errors.push(e))
            .ok();
        // `currency: str = Field(default="usd")`: absent -> "usd"; present must be a string (null is not).
        let currency = if map.contains_key("currency") {
            req_string("body", map, "currency", None, None)
                .map_err(|e| errors.push(e))
                .ok()
        } else {
            Some("usd".to_owned())
        };
        match (name, credits, price, currency) {
            (Some(name), Some(credits), Some(price_cents), Some(currency)) if errors.is_empty() => {
                Ok(Self {
                    name,
                    credits,
                    price_cents,
                    currency,
                })
            }
            _ => Err(errors),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdatePackageRequest {
    pub name: Option<String>,
    pub credits: Option<i64>,
    pub price_cents: Option<i64>,
    pub active: Option<bool>,
}

impl UpdatePackageRequest {
    pub fn parse(raw: &RawBody) -> Result<Self, Vec<FieldError>> {
        let map = body_object(raw).map_err(|e| vec![e])?;
        let mut errors = Vec::new();
        let name = opt_string("body", map, "name", Some(1), Some(200))
            .map_err(|e| errors.push(e))
            .ok()
            .flatten();
        let credits = opt_int("body", map, "credits", IntBounds::gt_le(0, 1_000_000))
            .map_err(|e| errors.push(e))
            .ok()
            .flatten();
        let price_cents = opt_int("body", map, "priceCents", IntBounds::ge_le(0, 100_000_000))
            .map_err(|e| errors.push(e))
            .ok()
            .flatten();
        let active = opt_bool("body", map, "active")
            .map_err(|e| errors.push(e))
            .ok()
            .flatten();
        if errors.is_empty() {
            Ok(Self {
                name,
                credits,
                price_cents,
                active,
            })
        } else {
            Err(errors)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.credits.is_none()
            && self.price_cents.is_none()
            && self.active.is_none()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UpdatePricingRequest {
    pub value: Value,
}

impl UpdatePricingRequest {
    pub fn parse(raw: &RawBody) -> Result<Self, Vec<FieldError>> {
        let map = body_object(raw).map_err(|e| vec![e])?;
        req_any("body", map, "value")
            .map(|v| Self { value: v.clone() })
            .map_err(|e| vec![e])
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DonationRequest {
    pub amount_usd: Dec,
}

impl DonationRequest {
    pub fn parse(raw: &RawBody) -> Result<Self, Vec<FieldError>> {
        let map = body_object(raw).map_err(|e| vec![e])?;
        let amount = req_decimal("body", map, "amountUsd", 1, 1_000_000).map_err(|e| vec![e])?;
        // `validate_cent_precision`: `value.as_tuple().exponent < -2`.
        if amount.exponent() < -2 {
            let input = map.get("amountUsd").cloned().unwrap_or(Value::Null);
            return Err(vec![value_error(
                "body",
                "amountUsd",
                "donation amount must be in whole cents",
                &input,
            )]);
        }
        Ok(Self { amount_usd: amount })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipRoleRequest {
    pub role: String,
}

impl MembershipRoleRequest {
    pub fn parse(raw: &RawBody) -> Result<Self, Vec<FieldError>> {
        let map = body_object(raw).map_err(|e| vec![e])?;
        req_string("body", map, "role", None, None)
            .map(|role| Self { role })
            .map_err(|e| vec![e])
    }
}

/// `internal_donations.ApplyRequest`: `trigger: Literal["event", "pull"]`, `data: dict`, `eventId: str | None`,
/// `eventType: str | None`.
#[derive(Debug, Clone, PartialEq)]
pub struct ApplyRequest {
    pub trigger: crate::donation_sync::Trigger,
    pub data: Map<String, Value>,
    pub event_id: Option<String>,
    pub event_type: Option<String>,
}

impl ApplyRequest {
    pub fn parse(raw: &RawBody) -> Result<Self, Vec<FieldError>> {
        use crate::donation_sync::Trigger;
        let map = body_object(raw).map_err(|e| vec![e])?;
        let mut errors = Vec::new();
        let at = |field: &str| vec![Loc::from("body"), Loc::from(field)];

        let trigger = match req_any("body", map, "trigger") {
            Err(e) => {
                errors.push(e);
                None
            }
            Ok(Value::String(s)) if s == "event" => Some(Trigger::Event),
            Ok(Value::String(s)) if s == "pull" => Some(Trigger::Pull),
            Ok(other) => {
                let mut ctx = Map::new();
                ctx.insert("expected".to_owned(), json!("'event' or 'pull'"));
                errors.push(
                    FieldError::new(
                        "literal_error",
                        at("trigger"),
                        "Input should be 'event' or 'pull'",
                        other.clone(),
                    )
                    .with_ctx(ctx),
                );
                None
            }
        };
        let data = match req_any("body", map, "data") {
            Err(e) => {
                errors.push(e);
                None
            }
            Ok(Value::Object(m)) => Some(m.clone()),
            Ok(other) => {
                errors.push(FieldError::new(
                    "dict_type",
                    at("data"),
                    "Input should be a valid dictionary",
                    other.clone(),
                ));
                None
            }
        };
        let event_id = opt_string("body", map, "eventId", None, None)
            .map_err(|e| errors.push(e))
            .ok()
            .flatten();
        let event_type = opt_string("body", map, "eventType", None, None)
            .map_err(|e| errors.push(e))
            .ok()
            .flatten();
        match (trigger, data, errors.is_empty()) {
            (Some(trigger), Some(data), true) => Ok(Self {
                trigger,
                data,
                event_id,
                event_type,
            }),
            _ => Err(errors),
        }
    }
}

/// `InitOrgBillingRequest.createdAt: datetime`. Only the LOCAL calendar date of the value matters downstream
/// (`ensure_org_billing_state` reads `.day`, `.month`, `.year` of the possibly offset-aware datetime).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitOrgRequest {
    pub year: i64,
    pub month: u32,
    pub day: u32,
}

impl InitOrgRequest {
    pub fn parse(raw: &RawBody) -> Result<Self, Vec<FieldError>> {
        let map = body_object(raw).map_err(|e| vec![e])?;
        let value = map.get("createdAt").ok_or_else(|| {
            vec![FieldError::new(
                "missing",
                vec![Loc::from("body"), Loc::from("createdAt")],
                "Field required",
                Value::Object(map.clone()),
            )]
        })?;
        parse_datetime_local_date(value)
            .map(|(year, month, day)| Self { year, month, day })
            .map_err(|e| vec![e])
    }
}

fn datetime_error(value: &Value, reason: &str) -> FieldError {
    let mut ctx = Map::new();
    ctx.insert("error".to_owned(), json!(reason));
    FieldError::new(
        "datetime_parsing",
        vec![Loc::from("body"), Loc::from("createdAt")],
        format!("Input should be a valid datetime, {reason}"),
        value.clone(),
    )
    .with_ctx(ctx)
}

fn digits(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        None
    } else {
        text.parse().ok()
    }
}

/// pydantic v2 lax `datetime` (speedate): the LOCAL (year, month, day) of the value.
///
/// Accepts `YYYY-MM-DD`, `YYYY-MM-DD<T|t|_|space>HH:MM[:SS[.f]][Z|z|±HH[:]MM]`, and Unix timestamps (JSON numbers
/// or digit strings; values above 2e10 are milliseconds). Error reasons are speedate's wording for the common
/// failures; rarer ones fall back to a generic reason (recorded in the migration doc).
pub fn parse_datetime_local_date(value: &Value) -> Result<(i64, u32, u32), FieldError> {
    let from_seconds = |secs: f64| -> Result<(i64, u32, u32), FieldError> {
        let secs = if secs.abs() > 2e10 {
            secs / 1000.0
        } else {
            secs
        };
        if !secs.is_finite() {
            return Err(datetime_error(
                value,
                "dates before 0000 and after 9999 are not supported as unix timestamps",
            ));
        }
        let days = (secs / 86_400.0).floor() as i64;
        Ok(civil_from_days(days))
    };
    match value {
        Value::Number(n) => match n.as_f64() {
            Some(f) => from_seconds(f),
            None => Err(datetime_error(value, "invalid number")),
        },
        Value::String(text) => parse_datetime_string(value, text, &from_seconds),
        _ => Err(FieldError::new(
            "datetime_type",
            vec![Loc::from("body"), Loc::from("createdAt")],
            "Input should be a valid datetime",
            value.clone(),
        )),
    }
}

fn parse_datetime_string(
    value: &Value,
    text: &str,
    from_seconds: &dyn Fn(f64) -> Result<(i64, u32, u32), FieldError>,
) -> Result<(i64, u32, u32), FieldError> {
    let bad = |reason: &str| datetime_error(value, reason);
    if text.is_empty() {
        return Err(bad("input is too short"));
    }
    if text
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'.' || b == b'-')
        && !text.contains("--")
    {
        // A numeric string is a Unix timestamp unless it is shaped like a date.
        let looks_like_date = text.len() >= 10 && text.as_bytes().get(4) == Some(&b'-');
        if !looks_like_date && let Ok(f) = text.parse::<f64>() {
            return from_seconds(f);
        }
    }
    let b = text.as_bytes();
    if b.len() < 10 {
        return Err(bad("input is too short"));
    }
    let year = digits(&text[0..4]).ok_or_else(|| bad("invalid character in year"))?;
    if b[4] != b'-' {
        return Err(bad("invalid character in year"));
    }
    let month = digits(&text[5..7]).ok_or_else(|| bad("invalid character in month"))?;
    if b[7] != b'-' {
        return Err(bad("invalid character in month"));
    }
    let day = digits(&text[8..10]).ok_or_else(|| bad("invalid character in day"))?;
    if !(1..=12).contains(&month) {
        return Err(bad("month value is outside expected range of 1-12"));
    }
    let month = month as u32;
    if day < 1 || day as u32 > days_in_month(year, month) {
        return Err(bad("day value is outside expected range"));
    }
    if b.len() > 10 {
        if !matches!(b[10], b'T' | b't' | b'_' | b' ') {
            return Err(bad(
                "invalid datetime separator, expected `T`, `t`, `_` or space",
            ));
        }
        let rest = &text[11..];
        // HH:MM[:SS[.f+]] then an optional zone.
        let (clock, zone) = match rest.find(['Z', 'z', '+', '-']) {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let mut parts = clock.split(':');
        let hour = parts
            .next()
            .and_then(digits)
            .ok_or_else(|| bad("invalid character in hour"))?;
        let minute = parts
            .next()
            .and_then(digits)
            .ok_or_else(|| bad("invalid character in minute"))?;
        if hour > 23 {
            return Err(bad("hour value is outside expected range of 0-23"));
        }
        if minute > 59 {
            return Err(bad("minute value is outside expected range of 0-59"));
        }
        if let Some(sec) = parts.next() {
            let (whole, frac) = sec.split_once('.').unwrap_or((sec, ""));
            let s = digits(whole).ok_or_else(|| bad("invalid character in second"))?;
            if s > 59 {
                return Err(bad("second value is outside expected range of 0-59"));
            }
            if !frac.is_empty() && digits(frac).is_none() {
                return Err(bad("invalid digit in fraction"));
            }
        }
        if parts.next().is_some() {
            return Err(bad("unexpected extra characters at the end of the input"));
        }
        if !zone.is_empty() && !matches!(zone, "Z" | "z") {
            let sign_ok = zone.starts_with('+') || zone.starts_with('-');
            let body = zone.get(1..).unwrap_or("").replace(':', "");
            if !sign_ok || body.len() != 4 || digits(&body).is_none() {
                return Err(bad("invalid timezone offset"));
            }
        }
    }
    // The local date, exactly as written (the offset is kept by the Python datetime, not applied).
    let _ = days_from_civil(year, month, day as u32);
    Ok((year, month, day as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_request_reports_all_errors_in_declaration_order() {
        let raw = RawBody::Json(json!({"credits": 0, "displayCurrency": "TOOLONGCCY"}));
        let errors = CreditsRequest::parse(&raw).unwrap_err();
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].kind, "greater_than");
        assert_eq!(errors[1].kind, "string_too_long");
        let ok = CreditsRequest::parse(&RawBody::Json(json!({"credits": 10}))).unwrap();
        assert_eq!(
            ok,
            CreditsRequest {
                credits: 10,
                display_currency: None
            }
        );
    }

    #[test]
    fn donation_amount_must_be_whole_cents() {
        assert!(DonationRequest::parse(&RawBody::Json(json!({"amountUsd": "5.50"}))).is_ok());
        let e = DonationRequest::parse(&RawBody::Json(json!({"amountUsd": "5.505"}))).unwrap_err();
        assert_eq!(e[0].kind, "value_error");
        assert_eq!(
            e[0].msg,
            "Value error, donation amount must be in whole cents"
        );
        let e = DonationRequest::parse(&RawBody::Json(json!({"amountUsd": 0}))).unwrap_err();
        assert_eq!(e[0].kind, "greater_than_equal");
    }

    #[test]
    fn package_currency_defaults_to_usd() {
        let p = CreatePackageRequest::parse(&RawBody::Json(
            json!({"name":"a","credits":5,"priceCents":0}),
        ))
        .unwrap();
        assert_eq!(p.currency, "usd");
        assert!(
            CreatePackageRequest::parse(&RawBody::Json(
                json!({"name":"a","credits":5,"priceCents":0,"currency":null})
            ))
            .is_err()
        );
    }

    #[test]
    fn created_at_keeps_the_local_calendar_date() {
        let v = |s: &str| parse_datetime_local_date(&json!(s));
        assert_eq!(v("2026-11-23T23:30:00-05:00").unwrap(), (2026, 11, 23));
        assert_eq!(v("2026-11-23T01:00:00Z").unwrap(), (2026, 11, 23));
        assert_eq!(v("2026-01-31").unwrap(), (2026, 1, 31));
        assert_eq!(v("2026-02-30").unwrap_err().kind, "datetime_parsing");
        assert_eq!(v("garbage!!!").unwrap_err().kind, "datetime_parsing");
        assert_eq!(parse_datetime_local_date(&json!(0)).unwrap(), (1970, 1, 1));
        assert_eq!(
            parse_datetime_local_date(&json!([1])).unwrap_err().kind,
            "datetime_type"
        );
    }

    #[test]
    fn apply_request_follows_the_pydantic_model() {
        use crate::donation_sync::Trigger;
        let ok = ApplyRequest::parse(&RawBody::Json(json!({
            "trigger": "event", "data": {"a": 1}, "eventId": "evt_1", "eventType": "donation.paid"
        })))
        .unwrap();
        assert_eq!(ok.trigger, Trigger::Event);
        assert_eq!(ok.event_id.as_deref(), Some("evt_1"));
        let pull =
            ApplyRequest::parse(&RawBody::Json(json!({"trigger": "pull", "data": {}}))).unwrap();
        assert_eq!(
            (pull.trigger, pull.event_id, pull.event_type),
            (Trigger::Pull, None, None)
        );
        // every failing field is reported, in declaration order
        let e = ApplyRequest::parse(&RawBody::Json(
            json!({"trigger": "push", "data": [], "eventId": 5}),
        ))
        .unwrap_err();
        let kinds: Vec<_> = e.iter().map(|f| f.kind.as_str()).collect();
        assert_eq!(kinds, ["literal_error", "dict_type", "string_type"]);
        assert_eq!(e[0].msg, "Input should be 'event' or 'pull'");
        assert_eq!(e[0].ctx.as_ref().unwrap()["expected"], "'event' or 'pull'");
        let missing = ApplyRequest::parse(&RawBody::Json(json!({}))).unwrap_err();
        assert_eq!(missing.len(), 2);
        assert!(ApplyRequest::parse(&RawBody::Empty).is_err());
        // a null eventId / eventType is None
        assert!(
            ApplyRequest::parse(&RawBody::Json(
                json!({"trigger": "pull", "data": {}, "eventId": null})
            ))
            .is_ok()
        );
    }

    #[test]
    fn donation_request_ignores_unknown_fields_and_keeps_the_amount() {
        // `test_the_client_cannot_claim_a_status_or_extra_fields`: nothing but amountUsd is read.
        let r = DonationRequest::parse(&RawBody::Json(json!({
            "amountUsd": "5", "status": "completed", "aeivVersion": 9, "donorEmail": "x@y.z",
            "amountRefundedMinor": 500, "paymentProvider": "razorpay"
        })))
        .unwrap();
        assert_eq!(r.amount_usd.to_python_string(), "5");
        for bad in [
            json!(0),
            json!(-1),
            json!(0.99),
            json!(1.001),
            json!(1_000_000.01),
            json!("abc"),
            Value::Null,
        ] {
            assert!(
                DonationRequest::parse(&RawBody::Json(json!({"amountUsd": bad}))).is_err(),
                "{bad}"
            );
        }
        assert!(DonationRequest::parse(&RawBody::Json(json!({}))).is_err());
        assert!(DonationRequest::parse(&RawBody::Json(json!({"amountUsd": 1_000_000}))).is_ok());
    }
}
