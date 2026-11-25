//! pydantic-v2 / FastAPI-shaped field validation with NESTED locations (`["body", "events", 3,
//! "action"]`), for the request models of this service. Each helper records its error in `errors`
//! and returns `None` (or the field's default) so a route can report every failing field at once,
//! as pydantic does. The task-svc crate has a flatter sibling of this module; they should be merged
//! into one shared crate on the first real build (noted in the migration report).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_error::{FieldError, Loc};
use serde_json::{Map, Value, json};

pub(crate) type Errors = Vec<FieldError>;

pub(crate) fn loc_of(base: &[Loc], name: &str) -> Vec<Loc> {
    let mut loc = base.to_vec();
    loc.push(Loc::from(name));
    loc
}

pub(crate) fn index_loc(base: &[Loc], index: usize) -> Vec<Loc> {
    let mut loc = base.to_vec();
    loc.push(Loc::from(index as u64));
    loc
}

fn ctx(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

/// `str | None` / `str` with optional `min_length`/`max_length` (counted in characters). `default`
/// is returned for an absent key; JSON `null` is accepted only when `nullable`.
pub(crate) fn string_field(
    map: &Map<String, Value>,
    base: &[Loc],
    name: &str,
    min: usize,
    max: usize,
    nullable: bool,
    errors: &mut Errors,
) -> Option<String> {
    let value = map.get(name)?;
    if value.is_null() && nullable {
        return None;
    }
    let loc = loc_of(base, name);
    let Some(text) = value.as_str() else {
        errors.push(FieldError::new(
            "string_type",
            loc,
            "Input should be a valid string",
            value.clone(),
        ));
        return None;
    };
    let length = text.chars().count();
    if length < min {
        let plural = if min == 1 { "character" } else { "characters" };
        errors.push(
            FieldError::new(
                "string_too_short",
                loc,
                format!("String should have at least {min} {plural}"),
                value.clone(),
            )
            .with_ctx(ctx(&[("min_length", json!(min))])),
        );
        return None;
    }
    if length > max {
        let plural = if max == 1 { "character" } else { "characters" };
        errors.push(
            FieldError::new(
                "string_too_long",
                loc,
                format!("String should have at most {max} {plural}"),
                value.clone(),
            )
            .with_ctx(ctx(&[("max_length", json!(max))])),
        );
        return None;
    }
    Some(text.to_owned())
}

pub(crate) fn required_string(
    map: &Map<String, Value>,
    base: &[Loc],
    name: &str,
    min: usize,
    max: usize,
    errors: &mut Errors,
) -> Option<String> {
    if !map.contains_key(name) {
        errors.push(FieldError::new(
            "missing",
            loc_of(base, name),
            "Field required",
            Value::Object(map.clone()),
        ));
        return None;
    }
    string_field(map, base, name, min, max, false, errors)
}

/// pydantic lax `int` with `ge`/`le` (`nullable` allows JSON null): integers, integer-valued floats
/// and numeric strings.
pub(crate) fn int_field(
    map: &Map<String, Value>,
    base: &[Loc],
    name: &str,
    ge: i64,
    le: i64,
    nullable: bool,
    errors: &mut Errors,
) -> Option<i64> {
    let value = map.get(name)?;
    if value.is_null() && nullable {
        return None;
    }
    let loc = loc_of(base, name);
    let parsed: i64 = match value {
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int
            } else if let Some(float) = number.as_f64().filter(|f| f.fract() == 0.0) {
                if float.abs() > 1e15 {
                    i64::MAX
                } else {
                    float as i64
                }
            } else {
                errors.push(FieldError::new(
                    "int_from_float",
                    loc,
                    "Input should be a valid integer, got a number with a fractional part",
                    value.clone(),
                ));
                return None;
            }
        }
        Value::String(text) => match text.trim().parse::<i64>() {
            Ok(parsed) => parsed,
            Err(_) => {
                errors.push(FieldError::new(
                    "int_parsing",
                    loc,
                    "Input should be a valid integer, unable to parse string as an integer",
                    value.clone(),
                ));
                return None;
            }
        },
        other => {
            errors.push(FieldError::new(
                "int_type",
                loc,
                "Input should be a valid integer",
                other.clone(),
            ));
            return None;
        }
    };
    if parsed < ge {
        errors.push(
            FieldError::new(
                "greater_than_equal",
                loc,
                format!("Input should be greater than or equal to {ge}"),
                value.clone(),
            )
            .with_ctx(ctx(&[("ge", json!(ge))])),
        );
        return None;
    }
    if parsed > le {
        errors.push(
            FieldError::new(
                "less_than_equal",
                loc,
                format!("Input should be less than or equal to {le}"),
                value.clone(),
            )
            .with_ctx(ctx(&[("le", json!(le))])),
        );
        return None;
    }
    Some(parsed)
}

/// pydantic lax `bool`: JSON booleans, 0/1 (also 0.0/1.0) and the strings t/true/y/yes/on/1 and
/// f/false/n/no/off/0 in any case.
pub(crate) fn bool_field(
    map: &Map<String, Value>,
    base: &[Loc],
    name: &str,
    errors: &mut Errors,
) -> Option<bool> {
    let value = map.get(name)?;
    let loc = loc_of(base, name);
    match value {
        Value::Bool(flag) => Some(*flag),
        Value::Number(number) => match number.as_f64() {
            Some(1.0) => Some(true),
            Some(0.0) => Some(false),
            _ => {
                errors.push(FieldError::new(
                    "bool_parsing",
                    loc,
                    "Input should be a valid boolean, unable to interpret input",
                    value.clone(),
                ));
                None
            }
        },
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "1" | "t" | "true" | "y" | "yes" | "on" => Some(true),
            "0" | "f" | "false" | "n" | "no" | "off" => Some(false),
            _ => {
                errors.push(FieldError::new(
                    "bool_parsing",
                    loc,
                    "Input should be a valid boolean, unable to interpret input",
                    value.clone(),
                ));
                None
            }
        },
        other => {
            errors.push(FieldError::new(
                "bool_type",
                loc,
                "Input should be a valid boolean",
                other.clone(),
            ));
            None
        }
    }
}

/// A `Value::Object` item at `loc`, or the `model_attributes_type` error pydantic gives otherwise.
pub(crate) fn object_at<'a>(
    value: &'a Value,
    loc: Vec<Loc>,
    errors: &mut Errors,
) -> Option<&'a Map<String, Value>> {
    match value {
        Value::Object(map) => Some(map),
        other => {
            errors.push(FieldError::new(
                "model_attributes_type",
                loc,
                "Input should be a valid dictionary or object to extract fields from",
                other.clone(),
            ));
            None
        }
    }
}

/// A custom (`PydanticCustomError`) error: its own `type`, message with the context interpolated.
pub(crate) fn custom_error(
    kind: &str,
    loc: Vec<Loc>,
    message: String,
    input: &Value,
    ctx_pairs: &[(&str, Value)],
) -> FieldError {
    FieldError::new(kind, loc, message, input.clone()).with_ctx(ctx(ctx_pairs))
}

/// `ValueError` raised by a validator: type `value_error`, message `Value error, <message>`.
pub(crate) fn value_error(loc: Vec<Loc>, message: &str, input: &Value) -> FieldError {
    FieldError::new(
        "value_error",
        loc,
        format!("Value error, {message}"),
        input.clone(),
    )
    .with_ctx(ctx(&[("error", json!(message))]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Vec<Loc> {
        vec![Loc::from("body")]
    }

    #[test]
    fn nested_locations_and_lengths_are_reported() {
        let map = json!({"a": "toolong", "b": 5, "c": 200, "d": "x"})
            .as_object()
            .unwrap()
            .clone();
        let mut errors = Vec::new();
        assert_eq!(
            string_field(&map, &base(), "a", 1, 3, false, &mut errors),
            None
        );
        assert_eq!(
            string_field(&map, &base(), "b", 1, 3, false, &mut errors),
            None
        );
        assert_eq!(
            int_field(&map, &base(), "c", 0, 100, false, &mut errors),
            None
        );
        assert_eq!(
            required_string(&map, &base(), "zzz", 1, 3, &mut errors),
            None
        );
        assert_eq!(
            string_field(&map, &base(), "d", 1, 3, false, &mut errors).as_deref(),
            Some("x")
        );
        let kinds: Vec<&str> = errors.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "string_too_long",
                "string_type",
                "less_than_equal",
                "missing"
            ]
        );
        let deep = index_loc(&loc_of(&base(), "events"), 3);
        assert_eq!(deep.len(), 3);
    }

    #[test]
    fn absent_and_null_follow_nullability() {
        let map = json!({"n": null}).as_object().unwrap().clone();
        let mut errors = Vec::new();
        assert_eq!(
            string_field(&map, &base(), "n", 1, 3, true, &mut errors),
            None
        );
        assert!(errors.is_empty());
        assert_eq!(
            string_field(&map, &base(), "n", 1, 3, false, &mut errors),
            None
        );
        assert_eq!(
            errors.len(),
            1,
            "null is not a string unless the field is nullable"
        );
        assert_eq!(
            string_field(&map, &base(), "absent", 1, 3, false, &mut errors),
            None
        );
        assert_eq!(errors.len(), 1, "an absent optional key is simply absent");
    }
}
