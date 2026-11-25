//! Request-body validation with FastAPI / pydantic v2 error shapes, shared by the route modules
//! that port Pydantic request models. Every helper returns a `FieldError` whose `loc` is
//! `["body", <field>]`; a route collects them and answers with one 422 (pydantic reports every
//! failing field, not just the first).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_error::{ApiError, FieldError, Loc};
use serde_json::{Map, Value, json};

use crate::comments::RawBody;

pub(crate) fn validation_error(errors: Vec<FieldError>) -> ApiError {
    ApiError::validation(&errors)
}

fn field_loc(field: &str) -> Vec<Loc> {
    vec![Loc::from("body"), Loc::from(field)]
}

fn ctx(key: &str, value: Value) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert(key.to_owned(), value);
    map
}

/// The body as a JSON object, or the single error pydantic reports for anything else.
pub(crate) fn body_object(raw: &RawBody) -> Result<&Map<String, Value>, FieldError> {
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
    }
}

fn missing(map: &Map<String, Value>, field: &str) -> FieldError {
    FieldError::new(
        "missing",
        field_loc(field),
        "Field required",
        Value::Object(map.clone()),
    )
}

/// `str = Field(min_length=min, max_length=max)`: lengths count characters, not bytes.
pub(crate) fn body_string(
    map: &Map<String, Value>,
    field: &str,
    min: usize,
    max: usize,
) -> Result<String, FieldError> {
    let Some(value) = map.get(field) else {
        return Err(missing(map, field));
    };
    let Value::String(text) = value else {
        return Err(FieldError::new(
            "string_type",
            field_loc(field),
            "Input should be a valid string",
            value.clone(),
        ));
    };
    let length = text.chars().count();
    if length < min {
        let plural = if min == 1 { "character" } else { "characters" };
        return Err(FieldError::new(
            "string_too_short",
            field_loc(field),
            format!("String should have at least {min} {plural}"),
            value.clone(),
        )
        .with_ctx(ctx("min_length", json!(min))));
    }
    if length > max {
        let plural = if max == 1 { "character" } else { "characters" };
        return Err(FieldError::new(
            "string_too_long",
            field_loc(field),
            format!("String should have at most {max} {plural}"),
            value.clone(),
        )
        .with_ctx(ctx("max_length", json!(max))));
    }
    Ok(text.clone())
}

/// `str | None = None` with no length rule: an absent key or JSON `null` is `None`.
pub(crate) fn body_opt_string(
    map: &Map<String, Value>,
    field: &str,
) -> Result<Option<String>, FieldError> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(other) => Err(FieldError::new(
            "string_type",
            field_loc(field),
            "Input should be a valid string",
            other.clone(),
        )),
    }
}

/// `int | None = Field(default=None, ge=ge, le=le)` in pydantic's lax mode: JSON integers,
/// integer-valued floats, booleans and numeric strings are accepted.
pub(crate) fn body_opt_int(
    map: &Map<String, Value>,
    field: &str,
    ge: i64,
    le: i64,
) -> Result<Option<i64>, FieldError> {
    let value = match map.get(field) {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value,
    };
    let parsed: i64 = match value {
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int
            } else if let Some(float) = number
                .as_f64()
                .filter(|f| f.is_finite() && f.fract() == 0.0)
            {
                // Integer-valued floats within i64 range; anything larger falls through to the
                // bounds errors below.
                if float >= i64::MIN as f64 && float <= i64::MAX as f64 {
                    float as i64
                } else if float > 0.0 {
                    i64::MAX
                } else {
                    i64::MIN
                }
            } else if number.as_f64().is_some_and(f64::is_finite) {
                return Err(FieldError::new(
                    "int_from_float",
                    field_loc(field),
                    "Input should be a valid integer, got a number with a fractional part",
                    value.clone(),
                ));
            } else {
                i64::MAX
            }
        }
        Value::Bool(flag) => i64::from(*flag),
        Value::String(text) => text.trim().parse::<i64>().map_err(|_| {
            FieldError::new(
                "int_parsing",
                field_loc(field),
                "Input should be a valid integer, unable to parse string as an integer",
                value.clone(),
            )
        })?,
        other => {
            return Err(FieldError::new(
                "int_type",
                field_loc(field),
                "Input should be a valid integer",
                other.clone(),
            ));
        }
    };
    if parsed < ge {
        return Err(FieldError::new(
            "greater_than_equal",
            field_loc(field),
            format!("Input should be greater than or equal to {ge}"),
            value.clone(),
        )
        .with_ctx(ctx("ge", json!(ge))));
    }
    if parsed > le {
        return Err(FieldError::new(
            "less_than_equal",
            field_loc(field),
            format!("Input should be less than or equal to {le}"),
            value.clone(),
        )
        .with_ctx(ctx("le", json!(le))));
    }
    Ok(Some(parsed))
}

/// `list[str] = Field(default_factory=list, max_length=max)`: an absent key is the empty list; a
/// non-list is `list_type`; every non-string item is its own `string_type` error (`loc` has the item
/// index); the length rule is applied after the items validated.
pub(crate) fn body_string_list(
    map: &Map<String, Value>,
    field: &str,
    max: usize,
) -> Result<Vec<String>, Vec<FieldError>> {
    let Some(value) = map.get(field) else {
        return Ok(Vec::new());
    };
    let Value::Array(items) = value else {
        return Err(vec![FieldError::new(
            "list_type",
            field_loc(field),
            "Input should be a valid list",
            value.clone(),
        )]);
    };
    let mut out = Vec::with_capacity(items.len());
    let mut errors = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item {
            Value::String(text) => out.push(text.clone()),
            other => errors.push(FieldError::new(
                "string_type",
                vec![Loc::from("body"), Loc::from(field), Loc::from(index as u64)],
                "Input should be a valid string",
                other.clone(),
            )),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    if out.len() > max {
        let mut details = Map::new();
        details.insert("field_type".to_owned(), json!("List"));
        details.insert("max_length".to_owned(), json!(max));
        details.insert("actual_length".to_owned(), json!(out.len()));
        return Err(vec![
            FieldError::new(
                "too_long",
                field_loc(field),
                format!(
                    "List should have at most {max} items after validation, not {}",
                    out.len()
                ),
                value.clone(),
            )
            .with_ctx(details),
        ]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().expect("object").clone()
    }

    #[test]
    fn strings_count_characters_and_report_pydantic_errors() {
        let map = object(json!({"a": "é".repeat(4), "b": "", "c": 5}));
        assert_eq!(body_string(&map, "a", 1, 4).unwrap().chars().count(), 4);
        assert_eq!(
            body_string(&map, "a", 1, 3).unwrap_err().kind,
            "string_too_long"
        );
        assert_eq!(
            body_string(&map, "b", 1, 3).unwrap_err().kind,
            "string_too_short"
        );
        assert_eq!(
            body_string(&map, "c", 1, 3).unwrap_err().kind,
            "string_type"
        );
        let missing = body_string(&map, "zzz", 1, 3).unwrap_err();
        assert_eq!(missing.kind, "missing");
        assert_eq!(missing.input, Value::Object(map.clone()));
    }

    #[test]
    fn optional_int_follows_lax_pydantic_rules() {
        let map = object(json!({
            "ok": 3, "float": 4.0, "frac": 2.5, "text": " 5 ", "bad": "x", "low": 0,
            "high": 6, "flag": true, "nul": null, "list": [1]
        }));
        assert_eq!(body_opt_int(&map, "ok", 1, 5).unwrap(), Some(3));
        assert_eq!(body_opt_int(&map, "float", 1, 5).unwrap(), Some(4));
        assert_eq!(body_opt_int(&map, "text", 1, 5).unwrap(), Some(5));
        assert_eq!(body_opt_int(&map, "flag", 1, 5).unwrap(), Some(1));
        assert_eq!(body_opt_int(&map, "nul", 1, 5).unwrap(), None);
        assert_eq!(body_opt_int(&map, "absent", 1, 5).unwrap(), None);
        for (field, kind) in [
            ("frac", "int_from_float"),
            ("bad", "int_parsing"),
            ("low", "greater_than_equal"),
            ("high", "less_than_equal"),
            ("list", "int_type"),
        ] {
            assert_eq!(
                body_opt_int(&map, field, 1, 5).unwrap_err().kind,
                kind,
                "{field}"
            );
        }
    }

    #[test]
    fn a_non_object_body_is_one_error() {
        assert_eq!(body_object(&RawBody::Empty).unwrap_err().kind, "missing");
        assert_eq!(
            body_object(&RawBody::Json(json!([1]))).unwrap_err().kind,
            "model_attributes_type"
        );
        assert!(body_object(&RawBody::Json(json!({}))).is_ok());
    }
}
