//! A small port of the subset of Python's `decimal.Decimal` that billing's money maths uses:
//! parse, `+`, `*`, `/ 100`, `quantize(Decimal("0.01"), ROUND_HALF_UP)`,
//! `to_integral_value(ROUND_HALF_UP)`, comparison, and `str()`.
//!
//! Ports the arithmetic in `app/pricing_quote.py`, `app/purchase_settlement.py`
//! (`validate_paid_amount`) and `app/routes/donations.py`. The value is `coef * 10^exp` with the
//! exponent kept (Python keeps it too, and `str()` and pydantic's `as_tuple().exponent` depend on
//! it).
//!
//! Limits (deliberate): the coefficient is an `i128` (38 digits). Python's default context rounds
//! intermediate results to 28 significant digits; every product billing forms is far below that
//! (credits <= 1_000_000, rates have at most ~17 significant digits), and an operation that would
//! overflow `i128` returns `None` instead of silently rounding. NaN and Infinity are not
//! representable: [`Dec::parse`] returns `None` for them (every caller treats that as a rejection).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::cmp::Ordering;

#[derive(Clone, Copy, Debug)]
pub struct Dec {
    /// Signed coefficient. `-0` cannot be represented (sign of zero is not observable here).
    coef: i128,
    exp: i32,
}

fn pow10(n: u32) -> Option<i128> {
    10_i128.checked_pow(n)
}

impl Dec {
    pub const fn new(coef: i128, exp: i32) -> Self {
        Self { coef, exp }
    }

    pub const fn from_i64(value: i64) -> Self {
        Self {
            coef: value as i128,
            exp: 0,
        }
    }

    pub fn coef(&self) -> i128 {
        self.coef
    }

    /// Python `Decimal.as_tuple().exponent`.
    pub fn exponent(&self) -> i32 {
        self.exp
    }

    /// `Decimal(str)` for finite values: optional sign, digits with optional fraction, optional
    /// exponent. Surrounding whitespace is stripped (Python does); `_` separators are accepted by
    /// Python only inside digits and are not supported here (returns `None`).
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        let (neg, body) = match t.as_bytes().first()? {
            b'-' => (true, &t[1..]),
            b'+' => (false, &t[1..]),
            _ => (false, t),
        };
        let (mantissa, exp10) = match body.find(['e', 'E']) {
            Some(i) => (&body[..i], body[i + 1..].parse::<i32>().ok()?),
            None => (body, 0),
        };
        let (int_part, frac_part) = match mantissa.split_once('.') {
            Some((a, b)) => (a, b),
            None => (mantissa, ""),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return None;
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let digits = format!("{int_part}{frac_part}");
        let trimmed = digits.trim_start_matches('0');
        let coef: i128 = if trimmed.is_empty() {
            0
        } else {
            trimmed.parse().ok()?
        };
        let exp = exp10.checked_sub(i32::try_from(frac_part.len()).ok()?)?;
        Some(Self {
            coef: if neg { -coef } else { coef },
            exp,
        })
    }

    /// `Decimal(str(value))` for a float: Python's shortest repr, then parse. `None` for NaN/inf.
    pub fn from_float_repr(value: f64) -> Option<Self> {
        if !value.is_finite() {
            return None;
        }
        Self::parse(&bliss_observability::python_float_repr(value))
    }

    pub fn is_zero(&self) -> bool {
        self.coef == 0
    }

    pub fn is_negative(&self) -> bool {
        self.coef < 0
    }

    /// `a * b` (exact).
    #[allow(
        clippy::should_implement_trait,
        reason = "domain method with the legacy name; the std trait does not fit (fallible/unit semantics)"
    )]
    pub fn mul(self, other: Self) -> Option<Self> {
        Some(Self {
            coef: self.coef.checked_mul(other.coef)?,
            exp: self.exp.checked_add(other.exp)?,
        })
    }

    /// `a * 100`.
    pub fn times_100(self) -> Option<Self> {
        self.mul(Self::from_i64(100))
    }

    /// `a / Decimal("100")`, which is exact for every finite decimal (the exponent drops by 2).
    pub fn div_100(self) -> Option<Self> {
        Some(Self {
            coef: self.coef,
            exp: self.exp.checked_sub(2)?,
        })
    }

    fn aligned(self, other: Self) -> Option<(i128, i128, i32)> {
        let exp = self.exp.min(other.exp);
        let a = self
            .coef
            .checked_mul(pow10(u32::try_from(self.exp - exp).ok()?)?)?;
        let b = other
            .coef
            .checked_mul(pow10(u32::try_from(other.exp - exp).ok()?)?)?;
        Some((a, b, exp))
    }

    /// `a + b` (exact; the result exponent is the smaller of the two, as in Python).
    #[allow(
        clippy::should_implement_trait,
        reason = "domain method with the legacy name; the std trait does not fit (fallible/unit semantics)"
    )]
    pub fn add(self, other: Self) -> Option<Self> {
        let (a, b, exp) = self.aligned(other)?;
        Some(Self {
            coef: a.checked_add(b)?,
            exp,
        })
    }

    /// `quantize(Decimal(1).scaleb(target_exp), rounding=ROUND_HALF_UP)`: ties round away from
    /// zero. `target_exp = -2` is `_round_paise`.
    pub fn quantize_half_up(self, target_exp: i32) -> Option<Self> {
        if self.exp >= target_exp {
            let scale = pow10(u32::try_from(self.exp - target_exp).ok()?)?;
            return Some(Self {
                coef: self.coef.checked_mul(scale)?,
                exp: target_exp,
            });
        }
        let drop = u32::try_from(target_exp - self.exp).ok()?;
        let divisor = pow10(drop)?;
        let q = self.coef / divisor;
        let r = self.coef % divisor;
        // half-up: |r| * 2 >= divisor rounds the magnitude up.
        let bump = if r.unsigned_abs().checked_mul(2)? >= divisor.unsigned_abs() {
            if self.coef < 0 { -1 } else { 1 }
        } else {
            0
        };
        Some(Self {
            coef: q.checked_add(bump)?,
            exp: target_exp,
        })
    }

    /// `to_integral_value(ROUND_HALF_UP)` as an integer.
    pub fn to_integral_half_up(self) -> Option<i128> {
        let q = self.quantize_half_up(0)?;
        Some(q.coef)
    }

    /// True when the value has no fractional part (`x == x.to_integral_value()`).
    pub fn is_integral(&self) -> bool {
        if self.exp >= 0 {
            return true;
        }
        match pow10(u32::try_from(-self.exp).unwrap_or(u32::MAX)) {
            Some(d) => self.coef % d == 0,
            // exponent beyond i128: only zero is integral
            None => self.coef == 0,
        }
    }

    pub fn cmp_value(&self, other: &Self) -> Option<Ordering> {
        let (a, b, _) = self.aligned(*other)?;
        Some(a.cmp(&b))
    }

    pub fn lt_i64(&self, n: i64) -> bool {
        matches!(self.cmp_value(&Self::from_i64(n)), Some(Ordering::Less))
    }

    pub fn gt_i64(&self, n: i64) -> bool {
        matches!(self.cmp_value(&Self::from_i64(n)), Some(Ordering::Greater))
    }

    /// Python `str(Decimal)` (`to-scientific-string`).
    pub fn to_python_string(&self) -> String {
        let neg = self.coef < 0;
        let digits = self.coef.unsigned_abs().to_string();
        let n = digits.len() as i64;
        let exp = i64::from(self.exp);
        let adjusted = exp + n - 1;
        let mut out = String::new();
        if neg {
            out.push('-');
        }
        if exp <= 0 && adjusted >= -6 {
            if exp == 0 {
                out.push_str(&digits);
            } else {
                let frac = (-exp) as usize;
                if digits.len() > frac {
                    let split = digits.len() - frac;
                    out.push_str(&digits[..split]);
                    out.push('.');
                    out.push_str(&digits[split..]);
                } else {
                    out.push_str("0.");
                    out.push_str(&"0".repeat(frac - digits.len()));
                    out.push_str(&digits);
                }
            }
        } else {
            out.push_str(&digits[..1]);
            if digits.len() > 1 {
                out.push('.');
                out.push_str(&digits[1..]);
            }
            out.push('E');
            if adjusted >= 0 {
                out.push('+');
            }
            out.push_str(&adjusted.to_string());
        }
        out
    }
}

impl PartialEq for Dec {
    fn eq(&self, other: &Self) -> bool {
        matches!(self.cmp_value(other), Some(Ordering::Equal))
    }
}

impl std::fmt::Display for Dec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_python_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Dec {
        Dec::parse(s).unwrap()
    }

    #[test]
    fn parse_and_str_round_trip_like_python() {
        for (input, shown) in [
            ("10", "10"),
            ("89.1", "89.1"),
            ("0.01", "0.01"),
            ("100.00", "100.00"),
            ("-5.50", "-5.50"),
            ("0.0000001", "1E-7"),
            ("1E+3", "1E+3"),
            ("0.000001", "0.000001"),
            ("2", "2"),
        ] {
            assert_eq!(d(input).to_python_string(), shown, "{input}");
        }
        assert!(Dec::parse("NaN").is_none());
        assert!(Dec::parse("inf").is_none());
        assert!(Dec::parse("").is_none());
        assert!(Dec::parse("1.2.3").is_none());
        assert_eq!(d("  12.5 ").to_python_string(), "12.5");
    }

    #[test]
    fn quantize_rounds_ties_away_from_zero() {
        assert_eq!(
            d("0.125").quantize_half_up(-2).unwrap().to_python_string(),
            "0.13"
        );
        assert_eq!(
            d("0.124").quantize_half_up(-2).unwrap().to_python_string(),
            "0.12"
        );
        assert_eq!(
            d("-0.125").quantize_half_up(-2).unwrap().to_python_string(),
            "-0.13"
        );
        assert_eq!(
            d("5").quantize_half_up(-2).unwrap().to_python_string(),
            "5.00"
        );
        assert_eq!(d("2.5").to_integral_half_up(), Some(3));
        assert_eq!(d("3.5").to_integral_half_up(), Some(4));
        assert_eq!(d("-2.5").to_integral_half_up(), Some(-3));
    }

    #[test]
    fn pricing_arithmetic_matches_the_python_quote() {
        // credits=10, rate 89.1234, uplift 2 %, GST 18 %.
        let base_usd = Dec::from_i64(10).mul(d("1")).unwrap();
        let pre = base_usd
            .mul(d("89.1234"))
            .unwrap()
            .quantize_half_up(-2)
            .unwrap();
        assert_eq!(pre.to_python_string(), "891.23");
        let uplift = pre
            .mul(d("2"))
            .unwrap()
            .div_100()
            .unwrap()
            .quantize_half_up(-2)
            .unwrap();
        assert_eq!(uplift.to_python_string(), "17.82");
        let base = pre.add(uplift).unwrap().quantize_half_up(-2).unwrap();
        assert_eq!(base.to_python_string(), "909.05");
        let gst = base
            .mul(d("18"))
            .unwrap()
            .div_100()
            .unwrap()
            .quantize_half_up(-2)
            .unwrap();
        assert_eq!(gst.to_python_string(), "163.63");
        let total = base.add(gst).unwrap().quantize_half_up(-2).unwrap();
        assert_eq!(total.to_python_string(), "1072.68");
        assert_eq!(
            total.times_100().unwrap().to_integral_half_up(),
            Some(107_268)
        );
    }

    #[test]
    fn integrality_and_comparison() {
        assert!(d("100.0").is_integral());
        assert!(!d("100.5").is_integral());
        assert!(d("-1").lt_i64(0));
        assert!(d("1.5").gt_i64(1));
        assert_eq!(d("1.50"), d("1.5"));
        assert_eq!(d("5.500").exponent(), -3);
    }

    #[test]
    fn float_repr_conversion() {
        assert_eq!(
            Dec::from_float_repr(89.1).unwrap().to_python_string(),
            "89.1"
        );
        assert_eq!(
            Dec::from_float_repr(1e16).unwrap().to_python_string(),
            "1E+16"
        );
        assert!(Dec::from_float_repr(f64::NAN).is_none());
    }
}
