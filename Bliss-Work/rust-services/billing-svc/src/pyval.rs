//! Python value semantics that the legacy code relied on implicitly when reading JSON-typed values
//! (`billing_pricing.value`, Razorpay payloads): `isinstance(x, (int, float))` (a `bool` IS an `int`),
//! `int(x)` truncation, `str(float)` repr, `or` truthiness.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::Value;

/// `isinstance(v, (int, float))` then `int(v)`: bool, integer, or float truncated toward zero.
pub fn number_as_int(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(i)
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u).ok().or(Some(i64::MAX))
            } else {
                n.as_f64()
                    .filter(|f| f.is_finite())
                    .map(|f| f.trunc() as i64)
            }
        }
        _ => None,
    }
}

/// `isinstance(v, int | float)` (bool included) as an `f64`.
pub fn number_as_float(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// `isinstance(v, (int, float, str))` then `str(v)`; `None` for anything else AND for a bool, whose `str`
/// (`"True"`) is not a valid `Decimal` (legacy then falls back to its default).
pub fn decimal_source(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(i.to_string())
            } else if let Some(u) = n.as_u64() {
                Some(u.to_string())
            } else {
                n.as_f64().map(bliss_observability::python_float_repr)
            }
        }
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// Python `int(x)` on a JSON value as the payment code applies it to `amount`: int, float (truncated), bool,
/// or a numeric string; `None` where Python raises `TypeError`/`ValueError`.
pub fn py_int(value: &Value) -> Option<i128> {
    match value {
        Value::Bool(b) => Some(i128::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(i128::from(i))
            } else if let Some(u) = n.as_u64() {
                Some(i128::from(u))
            } else {
                n.as_f64()
                    .filter(|f| f.is_finite())
                    .map(|f| f.trunc() as i128)
            }
        }
        Value::String(s) => bliss_authz::py_int(s),
        _ => None,
    }
}

/// `str(int(paise) / 100)`: the rupee string the settlement validator takes (true division, then `repr`).
pub fn paise_to_rupees_str(value: &Value) -> Option<String> {
    let paise = py_int(value)?;
    Some(bliss_observability::python_float_repr(paise as f64 / 100.0))
}

/// Python truthiness of a JSON value (`x or default`).
pub fn truthy(value: &Value) -> bool {
    bliss_authz::truthy(value)
}

/// `str(value)` for any JSON value (used only for log fields and mismatch comparisons).
pub fn py_str(value: &Value) -> String {
    bliss_authz::py_str(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bool_counts_as_a_number_like_python() {
        assert_eq!(number_as_int(&json!(true)), Some(1));
        assert_eq!(number_as_int(&json!(5.9)), Some(5));
        assert_eq!(number_as_int(&json!(-5.9)), Some(-5));
        assert_eq!(number_as_int(&json!("5")), None);
        assert_eq!(decimal_source(&json!(true)), None);
        assert_eq!(decimal_source(&json!("2.5")), Some("2.5".to_owned()));
        assert_eq!(decimal_source(&json!(18)), Some("18".to_owned()));
    }

    #[test]
    fn paise_become_python_float_strings() {
        assert_eq!(
            paise_to_rupees_str(&json!(107_268)).as_deref(),
            Some("1072.68")
        );
        assert_eq!(paise_to_rupees_str(&json!(100)).as_deref(), Some("1.0"));
        assert_eq!(paise_to_rupees_str(&json!(null)), None);
        assert_eq!(paise_to_rupees_str(&json!("250")).as_deref(), Some("2.5"));
    }
}
