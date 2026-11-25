//! Server-side credit-purchase quote (port of `app/pricing_quote.py`): the ONLY place a purchase is priced.
//!
//! All INR values are rounded to paise with ROUND_HALF_UP via exact decimal arithmetic (`dec::Dec`), never
//! floats. 1 credit = 1 USD base. Uplift (`credit_uplift_pct`, default 2) is applied to the converted amount and
//! folded into the displayed base; GST (`credit_gst_pct`, default 18) is charged on the uplift-INCLUSIVE amount
//! (legacy flags this reading for GST-counsel confirmation; it is reproduced, not decided).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde_json::{Value, json};

use crate::dec::Dec;
use crate::error::{Fail, Res};
use crate::fx::Fx;
use crate::pyval::{decimal_source, number_as_int};
use crate::store::catalog;
use crate::timeutil::UtcTime;

const DEFAULT_UPLIFT_PCT: i64 = 2;
const DEFAULT_GST_PCT: i64 = 18;
const DEFAULT_FIRST_PURCHASE_MIN_CREDITS: i64 = 10;

#[derive(Clone, Debug)]
pub struct Quote {
    pub credits: i64,
    pub base_usd: Dec,
    pub usd_to_inr_rate: Dec,
    pub fx_source: String,
    pub fx_quoted_at: UtcTime,
    pub pre_uplift_inr: Dec,
    pub uplift_pct: Dec,
    pub uplift_inr: Dec,
    pub base_inr: Dec,
    pub gst_pct: Dec,
    pub gst_inr: Dec,
    pub total_inr: Dec,
    pub display_currency: Option<String>,
    pub display_currency_amount: Option<Dec>,
    pub breakdown: Value,
}

impl Quote {
    /// `as_cents`: `int((value * 100).to_integral_value(ROUND_HALF_UP))`.
    pub fn as_cents(value: Dec) -> Res<i64> {
        let cents = value
            .times_100()
            .and_then(Dec::to_integral_half_up)
            .ok_or_else(overflow)?;
        i64::try_from(cents).map_err(|_| overflow())
    }
}

fn overflow() -> Fail {
    Fail::unexpected("decimal arithmetic out of range")
}

/// `_round_paise`.
pub fn round_paise(value: Dec) -> Res<Dec> {
    value.quantize_half_up(-2).ok_or_else(overflow)
}

/// `_pricing_decimal`: `Decimal(str(value))` for an int/float/str config value, else (or when unparseable) the default.
async fn pricing_decimal(tx: &mut Tx, key: &str, default: i64) -> Res<Dec> {
    let value = catalog::pricing_value(tx, key).await?;
    let parsed = value
        .as_ref()
        .and_then(decimal_source)
        .and_then(|text| Dec::parse(&text));
    Ok(parsed.unwrap_or(Dec::from_i64(default)))
}

/// `first_purchase_min_credits`.
pub async fn first_purchase_min_credits(tx: &mut Tx) -> Res<i64> {
    let value = catalog::pricing_value(tx, "first_purchase_min_credits").await?;
    Ok(value
        .as_ref()
        .and_then(number_as_int)
        .unwrap_or(DEFAULT_FIRST_PURCHASE_MIN_CREDITS))
}

fn rate_to_dec(rate: f64) -> Res<Dec> {
    Dec::from_float_repr(rate).ok_or_else(|| Fail::Fx("fx rate is not finite".to_owned()))
}

/// `compute_quote`.
pub async fn compute_quote(
    tx: &mut Tx,
    fx: &Fx,
    credits: i64,
    display_currency: Option<&str>,
) -> Res<Quote> {
    if credits <= 0 {
        return Err(Fail::unexpected("credits must be positive"));
    }
    // `Decimal(credits) * Decimal("1")`
    let base_usd = Dec::from_i64(credits)
        .mul(Dec::from_i64(1))
        .ok_or_else(overflow)?;

    let (rate, source, fetched_at) = fx.get_usd_rate(tx, "INR").await?;
    let usd_to_inr_rate = rate_to_dec(rate)?;

    let pre_uplift_inr = round_paise(base_usd.mul(usd_to_inr_rate).ok_or_else(overflow)?)?;

    let uplift_pct = pricing_decimal(tx, "credit_uplift_pct", DEFAULT_UPLIFT_PCT).await?;
    let uplift_inr = round_paise(
        pre_uplift_inr
            .mul(uplift_pct)
            .and_then(Dec::div_100)
            .ok_or_else(overflow)?,
    )?;
    // the displayed "base INR" total
    let base_inr = round_paise(pre_uplift_inr.add(uplift_inr).ok_or_else(overflow)?)?;

    let gst_pct = pricing_decimal(tx, "credit_gst_pct", DEFAULT_GST_PCT).await?;
    // GST base = uplift-inclusive amount.
    let gst_inr = round_paise(
        base_inr
            .mul(gst_pct)
            .and_then(Dec::div_100)
            .ok_or_else(overflow)?,
    )?;

    let total_inr = round_paise(base_inr.add(gst_inr).ok_or_else(overflow)?)?;

    let display_upper = display_currency.map(|c| c.trim().to_uppercase());
    let mut display_amount: Option<Dec> = None;
    // `if display_currency and display_currency.strip().upper() != "INR"`
    if let (Some(raw), Some(upper)) = (display_currency, display_upper.as_deref())
        && !raw.is_empty()
        && upper != "INR"
    {
        let (disp_rate, _src, _at) = fx.get_usd_rate(tx, raw).await?;
        let display_rate = rate_to_dec(disp_rate)?;
        display_amount = Some(round_paise(
            base_usd.mul(display_rate).ok_or_else(overflow)?,
        )?);
    }
    // `display_currency.strip().upper() if display_currency else None`
    let display_currency_out = match display_currency {
        Some(raw) if !raw.is_empty() => display_upper.clone(),
        _ => None,
    };

    let breakdown = json!({
        "requestedCredits": credits,
        "baseUsd": base_usd.to_python_string(),
        "fx": {
            "usdToInr": usd_to_inr_rate.to_python_string(),
            "source": source,
            "quotedAt": fetched_at.isoformat(),
        },
        "preUpliftInr": pre_uplift_inr.to_python_string(),
        "upliftPct": uplift_pct.to_python_string(),
        "upliftInr": uplift_inr.to_python_string(),
        "baseInr": base_inr.to_python_string(),
        "gstPct": gst_pct.to_python_string(),
        "gstBase": "upliftInclusive",
        "gstInr": gst_inr.to_python_string(),
        "totalPayableInr": total_inr.to_python_string(),
        "displayCurrency": display_currency_out,
        "displayCurrencyAmount": display_amount.map(|d| d.to_python_string()),
    });

    Ok(Quote {
        credits,
        base_usd,
        usd_to_inr_rate,
        fx_source: source,
        fx_quoted_at: fetched_at,
        pre_uplift_inr,
        uplift_pct,
        uplift_inr,
        base_inr,
        gst_pct,
        gst_inr,
        total_inr,
        display_currency: display_currency_out,
        display_currency_amount: display_amount,
        breakdown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cents_round_half_up_like_python() {
        let d = |s: &str| Dec::parse(s).unwrap();
        assert_eq!(Quote::as_cents(d("1072.68")).unwrap(), 107_268);
        assert_eq!(Quote::as_cents(d("0.005")).unwrap(), 1); // 0.5 cent rounds half up
        assert_eq!(round_paise(d("2.675")).unwrap().to_python_string(), "2.68");
    }
}
