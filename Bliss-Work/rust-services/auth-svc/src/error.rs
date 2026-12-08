//! The canonical error envelope of auth-svc (`app/errors.py`), as a handler error type.
//!
//! ```json
//! {"error":{"code":"...","message":"...","requestId":"...","details":{...}}}
//! ```
//!
//! Differences from `bliss_error::ApiError`, which is why this type exists:
//!
//! * auth-svc's 422 handler DROPS `input` and `ctx` from every field error (so a too-short password
//!   is never echoed); `bliss_error::FieldError` always renders `input`.
//! * a domain `HTTPException(detail={"code","message",...extra})` (`routes/rbac_policy.py`) carries its
//!   own machine code and puts the remaining keys under `details`.
//! * a `sqlx` data exception (SQLSTATE class 22: malformed UUID bound to a `uuid` column, numeric
//!   out of range) is answered 400 `bad_request` / `invalid request` (`_data_error_handler`), never 500.
//!
//! The request id is read from the task-local `bliss_error::request_id`, which the request-id
//! middleware sets (`""` outside a request). Internal failures are logged and answered with the
//! generic 500 envelope; the cause is never sent.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

/// `app.errors._code_for_status`.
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

/// One entry of `error.details.fields` after auth-svc's handler has dropped `input` and `ctx`.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldIssue {
    pub kind: String,
    pub loc: Vec<Value>,
    pub msg: String,
}

impl FieldIssue {
    pub fn new(kind: &str, loc: &[&str], msg: impl Into<String>) -> Self {
        Self {
            kind: kind.to_owned(),
            loc: loc.iter().map(|s| json!(s)).collect(),
            msg: msg.into(),
        }
    }

    /// With a location that may hold list indexes.
    pub fn at(kind: &str, loc: Vec<Value>, msg: impl Into<String>) -> Self {
        Self {
            kind: kind.to_owned(),
            loc,
            msg: msg.into(),
        }
    }

    /// `["body", "<field>"]` / `missing`.
    pub fn body_missing(field: &str) -> Self {
        Self::new("missing", &["body", field], "Field required")
    }

    fn to_json(&self) -> Value {
        json!({"type": self.kind, "loc": self.loc, "msg": self.msg})
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApiErr {
    pub status: u16,
    pub code: Option<String>,
    pub message: String,
    pub details: Option<Value>,
    pub headers: Vec<(String, String)>,
}

pub type ApiResult<T> = Result<T, ApiErr>;

impl ApiErr {
    /// `HTTPException(status, "text")`.
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            code: None,
            message: message.into(),
            details: None,
            headers: Vec::new(),
        }
    }

    /// `HTTPException(status, {"code": code, "message": message, **extra})` (`rbac_error`).
    pub fn domain(
        status: u16,
        code: &str,
        message: impl Into<String>,
        extra: Option<Map<String, Value>>,
    ) -> Self {
        Self {
            status,
            code: Some(code.to_owned()),
            message: message.into(),
            details: extra.filter(|m| !m.is_empty()).map(Value::Object),
            headers: Vec::new(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(400, message)
    }
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(401, message)
    }
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(403, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(404, message)
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(409, message)
    }

    /// The generic 500. The cause must already have been logged by the caller.
    pub fn internal() -> Self {
        Self::new(500, "internal server error")
    }

    /// Log `cause` (never sent) and answer the generic 500.
    pub fn internal_logged(context: &str, cause: impl std::fmt::Display) -> Self {
        tracing::error!(context = context, error = %cause, "unhandled_exception");
        Self::internal()
    }

    /// 422 `request validation failed` with `details.fields` (no `input`, no `ctx`).
    pub fn validation(fields: Vec<FieldIssue>) -> Self {
        Self {
            status: 422,
            code: Some("validation_error".to_owned()),
            message: "request validation failed".to_owned(),
            details: Some(
                json!({"fields": fields.iter().map(FieldIssue::to_json).collect::<Vec<_>>()}),
            ),
            headers: Vec::new(),
        }
    }

    pub fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    /// 429 with `Retry-After`.
    pub fn rate_limited(message: impl Into<String>, retry_after: i64) -> Self {
        Self::new(429, message).with_header("Retry-After", retry_after.to_string())
    }

    pub fn code(&self) -> String {
        self.code
            .clone()
            .unwrap_or_else(|| code_for_status(self.status).to_owned())
    }

    pub fn body(&self, request_id: &str) -> Value {
        let mut inner = Map::new();
        inner.insert("code".into(), json!(self.code()));
        inner.insert("message".into(), json!(self.message));
        inner.insert("requestId".into(), json!(request_id));
        if let Some(details) = &self.details {
            inner.insert("details".into(), details.clone());
        }
        let mut outer = Map::new();
        outer.insert("error".into(), Value::Object(inner));
        Value::Object(outer)
    }
}

impl std::fmt::Display for ApiErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.status, self.message)
    }
}

impl std::error::Error for ApiErr {}

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        let request_id = bliss_error::request_id::current();
        let bytes = serde_json::to_vec(&self.body(&request_id)).unwrap_or_else(|_| {
            br#"{"error":{"code":"internal_error","message":"internal server error","requestId":""}}"#.to_vec()
        });
        let mut response = Response::new(Body::from(bytes));
        *response.status_mut() =
            StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let headers = response.headers_mut();
        headers.insert("content-type", HeaderValue::from_static("application/json"));
        headers.insert(
            "x-request-id",
            HeaderValue::from_str(&request_id).unwrap_or_else(|_| HeaderValue::from_static("")),
        );
        for (name, value) in &self.headers {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                headers.insert(name, value);
            }
        }
        response
    }
}

/// Seconds a client should wait before asking again after a database outage. Short: these are blips.
const DB_UNAVAILABLE_RETRY_AFTER_SECONDS: &str = "2";

/// The database being unreachable or saturated (pool timeout, I/O failure, SQLSTATE class 08 / 57P)
/// is an honest `503 service_unavailable` + `Retry-After`, not a 500: clients retry a 503 and show a
/// "temporarily unavailable" state, and a 500 reads as a bug. Everything else stays the generic 500.
/// Mirrors `app/errors.py::_db_error_handler`.
fn db_error(context: &str, error: bliss_db::DbError) -> ApiErr {
    if matches!(
        error,
        bliss_db::DbError::Unavailable | bliss_db::DbError::PoolExhausted
    ) {
        tracing::warn!(context = context, error = %error, "db_unavailable");
        return ApiErr::new(503, "service temporarily unavailable")
            .with_header("Retry-After", DB_UNAVAILABLE_RETRY_AFTER_SECONDS);
    }
    ApiErr::internal_logged(context, error)
}

impl From<sqlx::Error> for ApiErr {
    fn from(error: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &error
            && db.code().is_some_and(|code| code.starts_with("22"))
        {
            tracing::warn!("malformed_value_reached_db");
            return ApiErr::new(400, "invalid request");
        }
        db_error("sqlx", bliss_db::DbError::from(error))
    }
}

impl From<bliss_db::DbError> for ApiErr {
    fn from(error: bliss_db::DbError) -> Self {
        db_error("db", error)
    }
}

impl From<bliss_crypto::CryptoError> for ApiErr {
    fn from(error: bliss_crypto::CryptoError) -> Self {
        ApiErr::internal_logged("crypto", error)
    }
}

impl From<crate::tokens::TokenError> for ApiErr {
    fn from(error: crate::tokens::TokenError) -> Self {
        ApiErr::internal_logged("entropy", error)
    }
}

/// Router fallback: unknown path -> 404 `{"error":{"code":"not_found","message":"Not Found",...}}`
/// (Starlette's 404 `HTTPException("Not Found")` through `_http_exception_handler`).
pub async fn not_found_fallback() -> ApiErr {
    ApiErr::new(404, "Not Found")
}

/// Wrong method on a known path -> 405 `Method Not Allowed` (Starlette).
pub async fn method_not_allowed() -> ApiErr {
    ApiErr::new(405, "Method Not Allowed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_outage_is_a_503_with_retry_after_and_nothing_else_is() {
        for outage in [
            bliss_db::DbError::Unavailable,
            bliss_db::DbError::PoolExhausted,
        ] {
            let e = ApiErr::from(outage);
            assert_eq!(e.status, 503);
            assert!(e.headers.contains(&("Retry-After".to_owned(), "2".to_owned())));
            assert_eq!(e.body("rid")["error"]["code"], "service_unavailable");
        }
        // pool timeout / io through the sqlx conversion
        assert_eq!(ApiErr::from(sqlx::Error::PoolTimedOut).status, 503);
        assert_eq!(ApiErr::from(sqlx::Error::PoolClosed).status, 503);
        // anything that is about the request or the code keeps its 500
        let other = ApiErr::from(bliss_db::DbError::UniqueViolation(None));
        assert_eq!(other.status, 500);
        assert!(other.headers.is_empty());
        assert_eq!(ApiErr::from(sqlx::Error::RowNotFound).status, 500);
    }

    #[test]
    fn domain_error_carries_its_code_and_extras() {
        let mut extra = Map::new();
        extra.insert("transferPath".into(), json!("/auth/org/ownership/transfer"));
        let e = ApiErr::domain(409, "OWNER_TRANSFER_REQUIRED", "msg", Some(extra));
        let body = e.body("rid");
        assert_eq!(body["error"]["code"], "OWNER_TRANSFER_REQUIRED");
        assert_eq!(
            body["error"]["details"]["transferPath"],
            "/auth/org/ownership/transfer"
        );
        assert_eq!(body["error"]["requestId"], "rid");
    }

    #[test]
    fn plain_error_omits_details_and_maps_status_to_code() {
        let body = ApiErr::new(401, "invalid credentials").body("");
        assert_eq!(body["error"]["code"], "unauthorized");
        assert!(body["error"].get("details").is_none());
        assert_eq!(code_for_status(418), "bad_request");
        assert_eq!(code_for_status(507), "internal_error");
    }

    #[test]
    fn validation_drops_input_and_ctx() {
        let body = ApiErr::validation(vec![FieldIssue::body_missing("email")]).body("r");
        let field = &body["error"]["details"]["fields"][0];
        assert_eq!(field["type"], "missing");
        assert!(field.get("input").is_none() && field.get("ctx").is_none());
    }
}
