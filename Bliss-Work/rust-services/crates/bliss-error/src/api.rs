use serde_json::{Map, Value, json};

use crate::field::FieldError;
use crate::phrases::PHRASES;

/// The error `code` for an HTTP status (`_code_for_status`): the listed statuses map to
/// fixed strings; anything else is `internal_error` for 5xx and `bad_request` otherwise.
pub fn code_for_status(status: u16) -> &'static str {
    match status {
        400 => "bad_request",
        401 => "unauthorized",
        403 => "forbidden",
        404 => "not_found",
        409 => "conflict",
        422 => "validation_error",
        429 => "rate_limited",
        500 => "internal_error",
        502 | 503 => "service_unavailable",
        504 => "gateway_timeout",
        s if s >= 500 => "internal_error",
        _ => "bad_request",
    }
}

/// CPython `http.HTTPStatus(status).phrase`, the message of a `HTTPException` raised with no
/// detail. Statuses Python does not know have no phrase.
pub fn reason_phrase(status: u16) -> Option<&'static str> {
    PHRASES.iter().find(|(s, _)| *s == status).map(|(_, p)| *p)
}

/// A handler's error. Construct it, return it, and let the framework glue render it.
#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    status: u16,
    message: String,
    details: Option<Value>,
    headers: Vec<(String, String)>,
    /// Overrides `code_for_status` (reserved for codes the legacy handlers choose themselves).
    code: Option<&'static str>,
}

impl ApiError {
    /// `HTTPException(status, "text")`.
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            details: None,
            headers: Vec::new(),
            code: None,
        }
    }

    /// `HTTPException(status)`: the message is Python's phrase for the status.
    pub fn status_only(status: u16) -> Self {
        Self::new(status, reason_phrase(status).unwrap_or("request failed"))
    }

    /// `HTTPException(status, <non-string detail>)`: message `request failed`, the value
    /// under `details.detail`.
    pub fn with_detail_value(status: u16, detail: Value) -> Self {
        let mut e = Self::new(status, "request failed");
        e.details = Some(json!({ "detail": detail }));
        e
    }

    /// `RequestValidationError`: 422, `details.fields` = the field errors.
    pub fn validation(fields: &[FieldError]) -> Self {
        let mut e = Self::new(422, "request validation failed");
        e.details =
            Some(json!({ "fields": fields.iter().map(FieldError::to_json).collect::<Vec<_>>() }));
        e.code = Some("validation_error");
        e
    }

    /// Any unhandled failure. The cause is NEVER part of the response.
    pub fn internal() -> Self {
        Self::new(500, "internal server error")
    }

    /// An extra response header (e.g. `Retry-After`), applied after `X-Request-Id`.
    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    pub fn code(&self) -> &'static str {
        self.code.unwrap_or_else(|| code_for_status(self.status))
    }

    /// The body, with `request_id` filled in (`""` when there is none).
    pub fn body(&self, request_id: &str) -> Value {
        let mut inner = Map::new();
        inner.insert("code".into(), json!(self.code()));
        inner.insert("message".into(), json!(self.message));
        inner.insert("requestId".into(), json!(request_id));
        if let Some(d) = &self.details {
            // The legacy handler omits `details` when it is empty/None.
            if !matches!(d, Value::Null) {
                inner.insert("details".into(), d.clone());
            }
        }
        let mut outer = Map::new();
        outer.insert("error".into(), Value::Object(inner));
        Value::Object(outer)
    }

    /// The exact bytes the legacy service sends (Starlette `JSONResponse`: compact separators,
    /// non-ASCII left as UTF-8).
    pub fn body_bytes(&self, request_id: &str) -> Vec<u8> {
        serde_json::to_vec(&self.body(request_id)).unwrap_or_else(|_| br#"{"error":{"code":"internal_error","message":"internal server error","requestId":""}}"#.to_vec())
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.status, self.message)
    }
}

impl std::error::Error for ApiError {}
