//! axum rendering: status, JSON body, `X-Request-Id` (always present, possibly empty, as in the
//! legacy handlers) and any extra headers, which are applied last and so can override it.

use axum_core::body::Body;
use axum_core::response::{IntoResponse, Response};
use http::{HeaderName, HeaderValue, StatusCode};

use crate::api::ApiError;
use crate::request_id;

fn render(e: &ApiError) -> Response {
    let rid = request_id::current();
    let mut resp = Response::new(Body::from(e.body_bytes(&rid)));
    *resp.status_mut() =
        StatusCode::from_u16(e.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let h = resp.headers_mut();
    h.insert("content-type", HeaderValue::from_static("application/json"));
    // The legacy handlers set the header unconditionally, even when the id is empty.
    h.insert(
        "x-request-id",
        HeaderValue::from_str(&rid).unwrap_or_else(|_| HeaderValue::from_static("")),
    );
    for (k, v) in e.headers() {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            h.insert(name, val);
        }
    }
    resp
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        render(&self)
    }
}

/// The response for a panicking handler (for tower-http's `CatchPanicLayer`): the generic 500
/// envelope, never the panic message.
pub fn panic_response() -> Response {
    render(&ApiError::internal())
}
