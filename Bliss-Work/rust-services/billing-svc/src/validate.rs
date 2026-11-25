//! Request validation with FastAPI / pydantic v2 error shapes (`{"type","loc","msg","input"[,"ctx"]}` inside the
//! 422 envelope), and FastAPI's ORDER of checks:
//!
//! 1. the body is read and JSON-decoded FIRST (a decode failure is a 422 `json_invalid` even for an
//!    unauthenticated caller);
//! 2. dependencies run (auth: 401/403/503, platform-operator 403);
//! 3. path/query/header and then body fields are validated and ALL their errors reported together (pydantic
//!    reports every failing field, in declaration order).
//!
//! Handlers call [`parse_body`] first, authenticate, then the field helpers below, then [`finish`].
//! Values follow pydantic's LAX mode (the legacy models use defaults): `int` accepts JSON integers,
//! integer-valued floats, booleans and numeric strings; `str` accepts only strings.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::http::HeaderMap;
use bliss_error::{ApiError, FieldError, Loc};
use serde_json::{Map, Value, json};

use crate::dec::Dec;

/// The decoded request body.
#[derive(Clone, Debug, PartialEq)]
pub enum RawBody {
    /// No body bytes, or JSON `null`: a required body is `missing`.
    Empty,
    Json(Value),
    /// A body whose content type is not JSON (FastAPI hands the model the raw bytes).
    Other(String),
}

fn ctx1(key: &str, value: Value) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert(key.to_owned(), value);
    map
}

fn is_json_content_type(headers: &HeaderMap) -> bool {
    match headers.get("content-type").and_then(|v| v.to_str().ok()) {
        None => true,
        Some(value) => {
            let main = value
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            main == "application/json"
                || (main.starts_with("application/") && main.ends_with("+json"))
        }
    }
}

/// Step 1: decode the body. A JSON error is `json_invalid` with `loc = ["body", <offset>]`.
pub fn parse_body(headers: &HeaderMap, bytes: &[u8]) -> Result<RawBody, ApiError> {
    if bytes.is_empty() {
        return Ok(RawBody::Empty);
    }
    if !is_json_content_type(headers) {
        return Ok(RawBody::Other(String::from_utf8_lossy(bytes).into_owned()));
    }
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Null) => Ok(RawBody::Empty),
        Ok(value) => Ok(RawBody::Json(value)),
        Err(error) => {
            // `e.pos` is a character offset; serde reports line/column, which is the offset on a
            // single-line body (the usual case). The decoder's message differs by failure kind in Python
            // ("Expecting value", "Extra data", ...); "Expecting value" is the common one.
            let position = u64::try_from(error.column().saturating_sub(1)).unwrap_or(0);
            Err(ApiError::validation(&[FieldError::new(
                "json_invalid",
                vec![Loc::from("body"), Loc::from(position)],
                "JSON decode error",
                json!({}),
            )
            .with_ctx(ctx1("error", json!("Expecting value")))]))
        }
    }
}

/// The body as an object, or the single error pydantic reports for anything else.
pub fn body_object(raw: &RawBody) -> Result<&Map<String, Value>, FieldError> {
    match raw {
        RawBody::Empty => Err(FieldError::new(
            "missing",
            vec![Loc::from("body")],
            "Field required",
            Value::Null,
        )),
        RawBody::Json(Value::Object(map)) => Ok(map),
        RawBody::Json(other) => Err(FieldError::new(
            "model_attributes_type",
            vec![Loc::from("body")],
            "Input should be a valid dictionary or object to extract fields from",
            other.clone(),
        )),
        RawBody::Other(text) => Err(FieldError::new(
            "model_attributes_type",
            vec![Loc::from("body")],
            "Input should be a valid dictionary or object to extract fields from",
            json!(text),
        )),
    }
}

/// Turn collected errors into the 422 response (or `Ok` when there are none).
pub fn finish(errors: Vec<FieldError>) -> Result<(), ApiError> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError::validation(&errors))
    }
}

fn loc(scope: &str, field: &str) -> Vec<Loc> {
    vec![Loc::from(scope), Loc::from(field)]
}

pub(crate) fn missing(scope: &str, field: &str, whole: &Map<String, Value>) -> FieldError {
    FieldError::new(
        "missing",
        loc(scope, field),
        "Field required",
        Value::Object(whole.clone()),
    )
}

/// Numeric bounds of a pydantic `Field(gt=, ge=, lt=, le=)` on an int.
#[derive(Clone, Copy, Debug, Default)]
pub struct IntBounds {
    pub gt: Option<i64>,
    pub ge: Option<i64>,
    pub le: Option<i64>,
}

impl IntBounds {
    pub const fn gt_le(gt: i64, le: i64) -> Self {
        Self {
            gt: Some(gt),
            ge: None,
            le: Some(le),
        }
    }

    pub const fn ge_le(ge: i64, le: i64) -> Self {
        Self {
            gt: None,
            ge: Some(ge),
            le: Some(le),
        }
    }
}

/// pydantic lax int from a JSON value (`Err` is the type error; bounds are applied by the caller).
fn lax_int(value: &Value, at: &[Loc]) -> Result<i128, FieldError> {
    let err = |kind: &str, msg: &str| FieldError::new(kind, at.to_vec(), msg, value.clone());
    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i128::from(i))
            } else if let Some(u) = n.as_u64() {
                Ok(i128::from(u))
            } else {
                let f = n.as_f64().unwrap_or(f64::NAN);
                if !f.is_finite() {
                    Err(err("finite_number", "Input should be a finite number"))
                } else if f.fract() != 0.0 {
                    Err(err(
                        "int_from_float",
                        "Input should be a valid integer, got a number with a fractional part",
                    ))
                } else if f >= i128::MAX as f64 {
                    Ok(i128::MAX)
                } else if f <= i128::MIN as f64 {
                    Ok(i128::MIN)
                } else {
                    Ok(f as i128)
                }
            }
        }
        Value::Bool(b) => Ok(i128::from(*b)),
        Value::String(text) => bliss_config::py::parse_int(text)
            .map(i128::from)
            .ok_or_else(|| {
                err(
                    "int_parsing",
                    "Input should be a valid integer, unable to parse string as an integer",
                )
            }),
        _ => Err(err("int_type", "Input should be a valid integer")),
    }
}

fn check_bounds(
    parsed: i128,
    bounds: IntBounds,
    value: &Value,
    at: &[Loc],
) -> Result<i64, FieldError> {
    let mk = |kind: &str, msg: String, key: &str, bound: i64| {
        FieldError::new(kind, at.to_vec(), msg, value.clone()).with_ctx(ctx1(key, json!(bound)))
    };
    if let Some(gt) = bounds.gt
        && parsed <= i128::from(gt)
    {
        return Err(mk(
            "greater_than",
            format!("Input should be greater than {gt}"),
            "gt",
            gt,
        ));
    }
    if let Some(ge) = bounds.ge
        && parsed < i128::from(ge)
    {
        return Err(mk(
            "greater_than_equal",
            format!("Input should be greater than or equal to {ge}"),
            "ge",
            ge,
        ));
    }
    if let Some(le) = bounds.le
        && parsed > i128::from(le)
    {
        return Err(mk(
            "less_than_equal",
            format!("Input should be less than or equal to {le}"),
            "le",
            le,
        ));
    }
    i64::try_from(parsed).map_err(|_| {
        FieldError::new(
            "int_parsing",
            at.to_vec(),
            "Input should be a valid integer, unable to parse string as an integer",
            value.clone(),
        )
    })
}

/// A required `int` field with bounds.
pub fn req_int(
    scope: &str,
    map: &Map<String, Value>,
    field: &str,
    bounds: IntBounds,
) -> Result<i64, FieldError> {
    let Some(value) = map.get(field) else {
        return Err(missing(scope, field, map));
    };
    let at = loc(scope, field);
    let parsed = lax_int(value, &at)?;
    check_bounds(parsed, bounds, value, &at)
}

/// `int | None = Field(default=None, ...)`: absent or `null` is `None`.
pub fn opt_int(
    scope: &str,
    map: &Map<String, Value>,
    field: &str,
    bounds: IntBounds,
) -> Result<Option<i64>, FieldError> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => req_int(scope, map, field, bounds).map(Some),
    }
}

/// An `int` query parameter with a default (`Query(default=d, ge=, le=)`), from its raw string.
pub fn query_int(
    raw: Option<&str>,
    field: &str,
    default: i64,
    bounds: IntBounds,
) -> Result<i64, FieldError> {
    let Some(raw) = raw else {
        return Ok(default);
    };
    let at = loc("query", field);
    let value = Value::String(raw.to_owned());
    let parsed = lax_int(&value, &at)?;
    check_bounds(parsed, bounds, &value, &at)
}

/// A `str` query parameter with `max_length` (`Query(default=None, max_length=n)`), from its raw value. An absent
/// parameter is `None`; an empty one is `Some("")`.
pub fn query_string_max(
    raw: Option<&str>,
    field: &str,
    max: usize,
) -> Result<Option<String>, FieldError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let value = Value::String(raw.to_owned());
    check_len(raw, None, Some(max), &loc("query", field), &value)?;
    Ok(Some(raw.to_owned()))
}

fn string_error(
    kind: &str,
    msg: String,
    at: Vec<Loc>,
    value: &Value,
    key: &str,
    n: usize,
) -> FieldError {
    FieldError::new(kind, at, msg, value.clone()).with_ctx(ctx1(key, json!(n)))
}

fn check_len(
    text: &str,
    min: Option<usize>,
    max: Option<usize>,
    at: &[Loc],
    value: &Value,
) -> Result<(), FieldError> {
    let n = text.chars().count();
    if let Some(min) = min
        && n < min
    {
        let plural = if min == 1 { "character" } else { "characters" };
        return Err(string_error(
            "string_too_short",
            format!("String should have at least {min} {plural}"),
            at.to_vec(),
            value,
            "min_length",
            min,
        ));
    }
    if let Some(max) = max
        && n > max
    {
        let plural = if max == 1 { "character" } else { "characters" };
        return Err(string_error(
            "string_too_long",
            format!("String should have at most {max} {plural}"),
            at.to_vec(),
            value,
            "max_length",
            max,
        ));
    }
    Ok(())
}

/// A required `str` (optionally length-bounded; lengths count characters).
pub fn req_string(
    scope: &str,
    map: &Map<String, Value>,
    field: &str,
    min: Option<usize>,
    max: Option<usize>,
) -> Result<String, FieldError> {
    let Some(value) = map.get(field) else {
        return Err(missing(scope, field, map));
    };
    let at = loc(scope, field);
    let Value::String(text) = value else {
        return Err(FieldError::new(
            "string_type",
            at,
            "Input should be a valid string",
            value.clone(),
        ));
    };
    check_len(text, min, max, &at, value)?;
    Ok(text.clone())
}

/// `str | None = None` (absent or `null` is `None`).
pub fn opt_string(
    scope: &str,
    map: &Map<String, Value>,
    field: &str,
    min: Option<usize>,
    max: Option<usize>,
) -> Result<Option<String>, FieldError> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => req_string(scope, map, field, min, max).map(Some),
    }
}

/// `bool | None = None` in lax mode.
pub fn opt_bool(
    scope: &str,
    map: &Map<String, Value>,
    field: &str,
) -> Result<Option<bool>, FieldError> {
    let value = match map.get(field) {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v,
    };
    let at = loc(scope, field);
    let bad = || {
        FieldError::new(
            "bool_parsing",
            at.clone(),
            "Input should be a valid boolean, unable to interpret input",
            value.clone(),
        )
    };
    match value {
        Value::Bool(b) => Ok(Some(*b)),
        Value::Number(n) => match n.as_i64() {
            Some(0) => Ok(Some(false)),
            Some(1) => Ok(Some(true)),
            _ => Err(bad()),
        },
        Value::String(text) => match text.to_ascii_lowercase().as_str() {
            "1" | "true" | "t" | "yes" | "y" | "on" => Ok(Some(true)),
            "0" | "false" | "f" | "no" | "n" | "off" => Ok(Some(false)),
            _ => Err(bad()),
        },
        _ => Err(FieldError::new(
            "bool_type",
            at,
            "Input should be a valid boolean",
            value.clone(),
        )),
    }
}

/// A required field typed `object` (any JSON value, `null` included).
pub fn req_any<'a>(
    scope: &str,
    map: &'a Map<String, Value>,
    field: &str,
) -> Result<&'a Value, FieldError> {
    map.get(field).ok_or_else(|| missing(scope, field, map))
}

/// Python `str(value)` of a JSON number as pydantic's Decimal validator sees it (`Decimal(str(float))`).
fn decimal_source(value: &Value) -> Option<String> {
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
        Value::String(text) => Some(text.trim().to_owned()),
        _ => None,
    }
}

/// `Decimal = Field(ge=ge, le=le)` (the donation amount). Returns the parsed value; the caller applies any
/// after-validator.
pub fn req_decimal(
    scope: &str,
    map: &Map<String, Value>,
    field: &str,
    ge: i64,
    le: i64,
) -> Result<Dec, FieldError> {
    let Some(value) = map.get(field) else {
        return Err(missing(scope, field, map));
    };
    let at = loc(scope, field);
    let Some(source) = decimal_source(value) else {
        return Err(FieldError::new(
            "decimal_type",
            at,
            "Decimal input should be an integer, float, string or Decimal object",
            value.clone(),
        ));
    };
    let lowered = source.to_ascii_lowercase();
    let lowered = lowered.trim_start_matches(['+', '-']);
    if matches!(lowered, "nan" | "inf" | "infinity" | "snan") {
        return Err(FieldError::new(
            "finite_number",
            at,
            "Input should be a finite number",
            value.clone(),
        ));
    }
    let Some(parsed) = Dec::parse(&source) else {
        return Err(FieldError::new(
            "decimal_parsing",
            at,
            "Input should be a valid decimal",
            value.clone(),
        ));
    };
    if parsed.lt_i64(ge) {
        return Err(FieldError::new(
            "greater_than_equal",
            at,
            format!("Input should be greater than or equal to {ge}"),
            value.clone(),
        )
        .with_ctx(ctx1("ge", json!(ge))));
    }
    if parsed.gt_i64(le) {
        return Err(FieldError::new(
            "less_than_equal",
            at,
            format!("Input should be less than or equal to {le}"),
            value.clone(),
        )
        .with_ctx(ctx1("le", json!(le))));
    }
    Ok(parsed)
}

/// A custom `@field_validator` that raised `ValueError(message)`: pydantic prefixes `Value error, `.
pub fn value_error(scope: &str, field: &str, message: &str, input: &Value) -> FieldError {
    FieldError::new(
        "value_error",
        loc(scope, field),
        format!("Value error, {message}"),
        input.clone(),
    )
    .with_ctx(ctx1("error", json!(message)))
}

/// Query string -> ordered pairs (last value wins for scalars, as Starlette's `QueryParams`).
pub fn query_pairs(query: Option<&str>) -> Vec<(String, String)> {
    form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

pub fn last_param<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .rev()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn int_bounds_report_pydantic_kinds_and_ctx() {
        let m =
            obj(json!({"a": 0, "b": 1_000_001, "c": "7", "d": 2.5, "e": "x", "f": 4.0, "g": true}));
        let b = IntBounds::gt_le(0, 1_000_000);
        assert_eq!(
            req_int("body", &m, "a", b).unwrap_err().kind,
            "greater_than"
        );
        assert_eq!(
            req_int("body", &m, "b", b).unwrap_err().kind,
            "less_than_equal"
        );
        assert_eq!(req_int("body", &m, "c", b).unwrap(), 7);
        assert_eq!(
            req_int("body", &m, "d", b).unwrap_err().kind,
            "int_from_float"
        );
        assert_eq!(req_int("body", &m, "e", b).unwrap_err().kind, "int_parsing");
        assert_eq!(req_int("body", &m, "f", b).unwrap(), 4);
        assert_eq!(req_int("body", &m, "g", b).unwrap(), 1);
        let missing = req_int("body", &m, "zz", b).unwrap_err();
        assert_eq!(missing.kind, "missing");
        assert_eq!(missing.input, Value::Object(m.clone()));
    }

    #[test]
    fn query_int_defaults_and_bounds() {
        let b = IntBounds::ge_le(1, 200);
        assert_eq!(query_int(None, "limit", 50, b).unwrap(), 50);
        assert_eq!(query_int(Some("200"), "limit", 50, b).unwrap(), 200);
        assert_eq!(
            query_int(Some("0"), "limit", 50, b).unwrap_err().kind,
            "greater_than_equal"
        );
        assert_eq!(
            query_int(Some("201"), "limit", 50, b).unwrap_err().kind,
            "less_than_equal"
        );
        assert_eq!(
            query_int(Some("x"), "limit", 50, b).unwrap_err().loc,
            vec![Loc::from("query"), Loc::from("limit")]
        );
    }

    #[test]
    fn strings_count_characters() {
        let m = obj(json!({"n": "ab", "e": "", "t": 5, "long": "é".repeat(9)}));
        assert_eq!(
            req_string("body", &m, "n", Some(1), Some(200)).unwrap(),
            "ab"
        );
        assert_eq!(
            req_string("body", &m, "e", Some(1), Some(200))
                .unwrap_err()
                .kind,
            "string_too_short"
        );
        assert_eq!(
            req_string("body", &m, "t", None, None).unwrap_err().kind,
            "string_type"
        );
        assert_eq!(
            opt_string("body", &m, "long", None, Some(8))
                .unwrap_err()
                .kind,
            "string_too_long"
        );
        assert_eq!(
            opt_string("body", &m, "absent", None, Some(8)).unwrap(),
            None
        );
    }

    #[test]
    fn decimal_amounts_follow_the_donation_rules() {
        let m = obj(
            json!({"ok": "5.50", "low": 0.5, "high": "2000000", "bad": "abc", "nan": "NaN", "list": [1], "n": 7}),
        );
        assert_eq!(
            req_decimal("body", &m, "ok", 1, 1_000_000)
                .unwrap()
                .to_python_string(),
            "5.50"
        );
        assert_eq!(
            req_decimal("body", &m, "low", 1, 1_000_000)
                .unwrap_err()
                .kind,
            "greater_than_equal"
        );
        assert_eq!(
            req_decimal("body", &m, "high", 1, 1_000_000)
                .unwrap_err()
                .kind,
            "less_than_equal"
        );
        assert_eq!(
            req_decimal("body", &m, "bad", 1, 1_000_000)
                .unwrap_err()
                .kind,
            "decimal_parsing"
        );
        assert_eq!(
            req_decimal("body", &m, "nan", 1, 1_000_000)
                .unwrap_err()
                .kind,
            "finite_number"
        );
        assert_eq!(
            req_decimal("body", &m, "list", 1, 1_000_000)
                .unwrap_err()
                .kind,
            "decimal_type"
        );
        assert!(req_decimal("body", &m, "n", 1, 1_000_000).is_ok());
    }

    #[test]
    fn body_decoding_order_and_shapes() {
        let h = HeaderMap::new();
        assert_eq!(parse_body(&h, b"").unwrap(), RawBody::Empty);
        assert_eq!(parse_body(&h, b"null").unwrap(), RawBody::Empty);
        assert_eq!(parse_body(&h, b"{bad").unwrap_err().status(), 422);
        assert_eq!(
            body_object(&RawBody::Json(json!([1]))).unwrap_err().kind,
            "model_attributes_type"
        );
        assert_eq!(body_object(&RawBody::Empty).unwrap_err().kind, "missing");
    }

    #[test]
    fn bool_lax_spellings() {
        let m = obj(json!({"a": "yes", "b": 0, "c": 2, "d": [1], "e": null}));
        assert_eq!(opt_bool("body", &m, "a").unwrap(), Some(true));
        assert_eq!(opt_bool("body", &m, "b").unwrap(), Some(false));
        assert_eq!(opt_bool("body", &m, "c").unwrap_err().kind, "bool_parsing");
        assert_eq!(opt_bool("body", &m, "d").unwrap_err().kind, "bool_type");
        assert_eq!(opt_bool("body", &m, "e").unwrap(), None);
    }

    #[test]
    fn a_query_string_is_bounded_in_characters() {
        assert_eq!(query_string_max(None, "before", 36).unwrap(), None);
        assert_eq!(
            query_string_max(Some(""), "before", 36).unwrap().as_deref(),
            Some("")
        );
        assert!(query_string_max(Some(&"é".repeat(36)), "before", 36).is_ok());
        let e = query_string_max(Some(&"x".repeat(37)), "before", 36).unwrap_err();
        assert_eq!(e.kind, "string_too_long");
        assert_eq!(e.msg, "String should have at most 36 characters");
    }
}
