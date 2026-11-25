//! pydantic-shaped request validation for the handful of JSON bodies this service accepts.
//!
//! FastAPI validates the body BEFORE the handler runs, so these errors precede every check the
//! handler performs. The error documents use the shared `bliss-error` shape.

use bliss_error::{ApiError, FieldError, Loc};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy)]
pub struct Field {
    pub name: &'static str,
    pub required: bool,
}

impl Field {
    pub const fn required(name: &'static str) -> Self {
        Self {
            name,
            required: true,
        }
    }
    pub const fn optional(name: &'static str) -> Self {
        Self {
            name,
            required: false,
        }
    }
}

/// Parse `bytes` as a JSON object whose listed fields are strings (`str` / `str | None`).
/// Unknown fields are ignored (pydantic default). Returns the object on success.
pub fn validate_object(bytes: &[u8], fields: &[Field]) -> Result<Map<String, Value>, ApiError> {
    let body: Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(error) => {
            let mut ctx = Map::new();
            ctx.insert("error".into(), json!("Expecting value"));
            return Err(ApiError::validation(&[FieldError::new(
                "json_invalid",
                vec![
                    Loc::from("body"),
                    Loc::from(error.column().saturating_sub(1) as u64),
                ],
                "JSON decode error",
                json!({}),
            )
            .with_ctx(ctx)]));
        }
    };
    let Value::Object(map) = &body else {
        return Err(ApiError::validation(&[FieldError::new(
            "model_attributes_type",
            vec![Loc::from("body")],
            "Input should be a valid dictionary or object to extract fields from",
            body.clone(),
        )]));
    };
    let mut errors = Vec::new();
    for field in fields {
        match map.get(field.name) {
            Some(Value::String(_)) => {}
            None if field.required => errors.push(FieldError::new(
                "missing",
                vec![Loc::from("body"), Loc::from(field.name)],
                "Field required",
                body.clone(),
            )),
            // An absent or null OPTIONAL field is `None`.
            None => {}
            Some(Value::Null) if !field.required => {}
            Some(other) => errors.push(FieldError::new(
                "string_type",
                vec![Loc::from("body"), Loc::from(field.name)],
                "Input should be a valid string",
                other.clone(),
            )),
        }
    }
    if errors.is_empty() {
        Ok(map.clone())
    } else {
        Err(ApiError::validation(&errors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIELDS: [Field; 2] = [Field::required("a"), Field::optional("b")];

    #[test]
    fn accepts_strings_and_null_optionals() {
        assert!(validate_object(br#"{"a":"x","b":null,"extra":1}"#, &FIELDS).is_ok());
        assert!(validate_object(br#"{"a":"x"}"#, &FIELDS).is_ok());
    }

    #[test]
    fn rejects_missing_wrong_type_and_non_objects_with_pydantic_types() {
        for (body, kind) in [
            (&br#"{}"#[..], "missing"),
            (br#"{"a":1}"#, "string_type"),
            (br#"{"a":"x","b":2}"#, "string_type"),
            (br#"{"a":null}"#, "string_type"),
            (br#"[1]"#, "model_attributes_type"),
            (br#"not json"#, "json_invalid"),
        ] {
            let error = validate_object(body, &FIELDS).unwrap_err();
            assert_eq!(error.status(), 422);
            let rendered = error.body("rid").to_string();
            assert!(rendered.contains(kind), "{body:?} -> {rendered}");
        }
    }
}
