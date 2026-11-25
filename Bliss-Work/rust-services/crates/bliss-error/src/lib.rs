//! The error envelope every Python service returns, reproduced exactly:
//!
//! ```json
//! {"error":{"code":"not_found","message":"…","requestId":"…","details":{…}}}
//! ```
//!
//! plus an `X-Request-Id` header (present even when the id is empty). Verified against the
//! real FastAPI handlers of `sticky-svc` (`app/errors.py`, mirrored by auth-svc and the other
//! Python services): see `tests/python_envelopes.rs` and `tests/data/python_envelopes.json`.
//!
//! The envelope is the PUBLIC contract; internal failures never leak into it. An unhandled
//! error is always `500 internal_error` / `"internal server error"` - the cause is logged by
//! the caller, never sent.

mod api;
mod field;
mod phrases;
pub mod request_id;

#[cfg(feature = "axum")]
mod axum_glue;

pub use api::{ApiError, code_for_status, reason_phrase};
#[cfg(feature = "axum")]
pub use axum_glue::panic_response;
pub use field::{FieldError, Loc};
