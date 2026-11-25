//! The canonical error envelope of the Go service (`internal/api/errors.go`):
//!
//! ```json
//! {"error":{"code":"forbidden","message":"forbidden","requestId":"..."}}
//! ```
//!
//! written with `json.Encoder` (trailing newline, HTML escaping). It is NOT the FastAPI shape the Python
//! services use, so `bliss-error` is not used here: the Go code owns codes the shared crate has no setter for
//! (`call_session_active`, `call_ended`, `share_active`, `payload_too_large`, ...). `details` (`writeAPIErrorDetails`) is emitted
//! only by the meeting-length refusal (`meeting_duration_exceeds_plan`); it is a sorted map of integers, like Go's `map[string]any`.
//!
//! `map_store_error` is `mapStoreError`: a store error to `(status, code, message)`. Only the sentinels whose
//! features are ported appear; the rest of the Go table is listed in the migration doc as remaining.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::BTreeMap;

use axum::response::{IntoResponse, Response};
use bliss_crypto::CryptoError;
use bliss_db::DbError;
use serde::Serialize;

use crate::gojson::json_response;
use crate::reqctx;

#[derive(Serialize)]
struct Body<'a> {
    error: Payload<'a>,
}

#[derive(Serialize)]
struct Payload<'a> {
    code: &'a str,
    message: &'a str,
    #[serde(rename = "requestId")]
    request_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<&'a BTreeMap<&'static str, i64>>,
}

/// `httpStatusToCode`: the default code for a status.
pub fn status_to_code(status: u16) -> &'static str {
    match status {
        400 => "bad_request",
        401 => "unauthorized",
        403 => "forbidden",
        404 => "not_found",
        409 => "conflict",
        422 => "validation_error",
        429 => "rate_limited",
        413 => "payload_too_large",
        504 => "gateway_timeout",
        503 => "service_unavailable",
        s if s >= 500 => "internal_error",
        _ => "bad_request",
    }
}

/// An error answered in the canonical envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
    pub retry_after: Option<&'static str>,
    /// The envelope's machine-readable `details` object (keys sorted, as Go encodes a map).
    pub details: Option<BTreeMap<&'static str, i64>>,
}

impl ApiError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            code: status_to_code(status),
            message: message.into(),
            retry_after: None,
            details: None,
        }
    }

    pub fn with_code(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retry_after: None,
            details: None,
        }
    }

    /// `writeAPIErrorDetails`.
    pub fn with_details(
        status: u16,
        code: &'static str,
        message: impl Into<String>,
        details: BTreeMap<&'static str, i64>,
    ) -> Self {
        Self {
            details: Some(details),
            ..Self::with_code(status, code, message)
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(400, message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(401, message)
    }

    pub fn internal() -> Self {
        Self::with_code(500, "internal_error", "internal error")
    }

    /// `writeRateLimited`: 429, `Retry-After: 60`, `rate_limited` / `too many requests`.
    pub fn rate_limited() -> Self {
        Self {
            status: 429,
            code: "rate_limited",
            message: "too many requests".to_owned(),
            retry_after: Some("60"),
            details: None,
        }
    }

    pub fn body_bytes(&self, request_id: &str) -> Vec<u8> {
        let mut bytes = crate::gojson::marshal(&Body {
            error: Payload {
                code: self.code,
                message: &self.message,
                request_id,
                details: self.details.as_ref(),
            },
        });
        bytes.push(b'\n');
        bytes
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.status, self.message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let request_id = reqctx::current();
        let mut response = json_response(
            self.status,
            &Body {
                error: Payload {
                    code: self.code,
                    message: &self.message,
                    request_id: &request_id,
                    details: self.details.as_ref(),
                },
            },
        );
        if let Some(value) = self.retry_after {
            response
                .headers_mut()
                .insert("retry-after", axum::http::HeaderValue::from_static(value));
        }
        // `mapErrR` logs every 5xx; the outer request-context layer logs the 403 "authdiag" line from this marker.
        response.extensions_mut().insert(ErrorStatus(self.status));
        response
    }
}

/// Response extension: the status of an error built by this module (read by the request-context layer to
/// reproduce `mapErrR`'s temporary 403 `authdiag` log line, see BW2-03).
#[derive(Clone, Copy, Debug)]
pub struct ErrorStatus(pub u16);

/// The errors a store operation reports (the Go `store.Err*` sentinels plus infrastructure failures).
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// `store.ErrForbidden`: not a member, cross-org, blocked, unknown id, ... (deliberately one answer).
    #[error("forbidden")]
    Forbidden,
    /// `store.ErrNotFound` / `pgx.ErrNoRows`.
    #[error("not found")]
    NotFound,
    /// `store.ErrLastOwner`.
    #[error("a channel must keep an owner — transfer ownership first")]
    LastOwner,
    /// A caller-input rule the Go store reports with the 400 `validation_error` mapping (`err.Error()` is the message).
    #[error("{0}")]
    Validation(String),
    #[error("a mail needs at least one recipient")]
    MailNoRecipients,
    #[error("at most 50 recipients per mail")]
    MailTooManyAddrs,
    #[error("subject must be at most 200 characters")]
    MailSubjectTooLong,
    #[error("body must be at most 100000 characters")]
    MailBodyTooLong,
    #[error("invalid email address: {0}")]
    MailInvalidAddress(String),
    #[error("none of these addresses could be delivered to")]
    MailNoDeliverable,
    #[error("this mail has already been sent")]
    MailAlreadySent,
    /// `store.ErrBlobGone`: the shared bytes were unlinked while the row was being saved (409).
    #[error("the uploaded file was removed while it was being saved; upload it again")]
    BlobGone,
    /// `store.ErrQuotaExceeded` (413).
    #[error("upload quota exceeded")]
    QuotaExceeded,
    /// `ErrMailDuplicate` carrying the existing mail id (inbound delivery answers `200 {"duplicate":true}`).
    #[error("mail already delivered")]
    MailDuplicate(String),
    /// `store.ErrBadStarCursor`: the star-history handler answers `400 invalid cursor`.
    #[error("invalid star history cursor")]
    BadStarCursor,
    /// A rule the Go mapper answers `422 validation_error` with `err.Error()` as the message (call transcript entries).
    #[error("{0}")]
    Unprocessable(String),
    /// A call-domain rule (`store.ErrCallEnded`, `ErrCallSessionActive`, ...), see `CallFailure`.
    #[error("{0}")]
    Call(CallFailure),
    /// A feature that the Rust service has not ported yet; answered 501 (never a silent success).
    #[error("{0} is not implemented by the Rust messaging-svc yet")]
    NotImplemented(&'static str),
    #[error("database: {0}")]
    Db(DbError),
    #[error("crypto: {0}")]
    Crypto(CryptoError),
    #[error("{0}")]
    Internal(String),
}

/// The call-domain sentinel errors of `store/calls*.go` and their `mapErr` answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CallFailure {
    #[error("call has ended")]
    Ended,
    #[error("call has not started yet")]
    NotStarted,
    #[error("call session is already active")]
    SessionActive,
    #[error("cannot start a call with yourself")]
    SelfCall,
    #[error("invite link is not valid")]
    InviteInvalid,
    #[error("only meetings can be joined by link")]
    NoInviteForKind,
    #[error("another participant is already sharing")]
    ShareActive,
    #[error("share source invalid")]
    ShareSourceInvalid,
    #[error("call has reached its participant limit")]
    Full,
    #[error("too many repeating meetings: cancel one before starting another")]
    TooManySeries,
    #[error("this meeting series was cancelled")]
    SeriesCancelled,
}

impl From<sqlx::Error> for StoreError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(DbError::from(error))
    }
}

impl From<DbError> for StoreError {
    fn from(error: DbError) -> Self {
        Self::Db(error)
    }
}

impl From<CryptoError> for StoreError {
    fn from(error: CryptoError) -> Self {
        Self::Crypto(error)
    }
}

impl StoreError {
    /// `isRetryable`: serialization failure (40001) and deadlock (40P01), which `DbError::Retryable` carries.
    /// (`DbError::is_retryable` also covers pool exhaustion and loss of the connection; the Go helper does NOT
    /// retry those, so they are excluded here.)
    pub fn is_serialization_failure(&self) -> bool {
        matches!(self, Self::Db(DbError::Retryable))
    }
}

/// `mapStoreError`.
pub fn map_store_error(error: &StoreError) -> ApiError {
    match error {
        StoreError::LastOwner => ApiError::with_code(
            409,
            "conflict",
            "a channel must keep an owner — transfer ownership first",
        ),
        StoreError::Forbidden => ApiError::with_code(403, "forbidden", "forbidden"),
        StoreError::NotFound => ApiError::with_code(404, "not_found", "not found"),
        StoreError::BlobGone => ApiError::with_code(409, "conflict", error.to_string()),
        StoreError::QuotaExceeded => {
            ApiError::with_code(413, "payload_too_large", "upload quota exceeded")
        }
        StoreError::MailNoRecipients => {
            ApiError::with_code(422, "validation_error", "add at least one recipient")
        }
        StoreError::MailTooManyAddrs
        | StoreError::MailSubjectTooLong
        | StoreError::MailBodyTooLong
        | StoreError::MailInvalidAddress(_) => {
            ApiError::with_code(422, "validation_error", error.to_string())
        }
        StoreError::MailNoDeliverable => ApiError::with_code(
            422,
            "validation_error",
            "none of these addresses could be delivered to",
        ),
        StoreError::MailAlreadySent => {
            ApiError::with_code(409, "conflict", "this mail has already been sent")
        }
        StoreError::BadStarCursor => ApiError::with_code(400, "bad_request", "invalid cursor"),
        StoreError::Validation(message) => {
            ApiError::with_code(400, "validation_error", message.clone())
        }
        StoreError::Unprocessable(message) => {
            ApiError::with_code(422, "validation_error", message.clone())
        }
        StoreError::Call(failure) => match failure {
            CallFailure::Ended => {
                ApiError::with_code(409, "call_ended", "this call has already ended")
            }
            CallFailure::NotStarted => {
                ApiError::with_code(409, "conflict", "this call has not started yet")
            }
            CallFailure::SessionActive => ApiError::with_code(
                409,
                "call_session_active",
                "this call is active on another device",
            ),
            CallFailure::SelfCall => {
                ApiError::with_code(400, "validation_error", failure.to_string())
            }
            CallFailure::InviteInvalid => {
                ApiError::with_code(404, "not_found", "this invite link is no longer valid")
            }
            CallFailure::NoInviteForKind => ApiError::with_code(
                400,
                "bad_request",
                "only meetings can be joined by link; a channel call is open to its channel members",
            ),
            CallFailure::ShareActive => ApiError::with_code(
                409,
                "share_active",
                "another participant is already sharing their screen",
            ),
            CallFailure::ShareSourceInvalid => ApiError::with_code(
                400,
                "validation_error",
                "source must be screen, window or tab",
            ),
            CallFailure::Full | CallFailure::TooManySeries | CallFailure::SeriesCancelled => {
                ApiError::with_code(409, "conflict", failure.to_string())
            }
        },
        StoreError::NotImplemented(feature) => ApiError::with_code(
            501,
            "not_implemented",
            format!("{feature} is not implemented by this build"),
        ),
        StoreError::MailDuplicate(_)
        | StoreError::Db(_)
        | StoreError::Crypto(_)
        | StoreError::Internal(_) => {
            // `mapErrR` logs the cause for every 5xx; the response says nothing about it.
            crate::slog::error(
                "request failed",
                &[
                    ("err", serde_json::json!(error.to_string())),
                    ("request_id", serde_json::json!(reqctx::current())),
                ],
            );
            ApiError::internal()
        }
    }
}

impl IntoResponse for StoreError {
    fn into_response(self) -> Response {
        map_store_error(&self).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_to_code_matches_the_go_table() {
        assert_eq!(status_to_code(400), "bad_request");
        assert_eq!(status_to_code(422), "validation_error");
        assert_eq!(status_to_code(413), "payload_too_large");
        assert_eq!(status_to_code(502), "internal_error");
        assert_eq!(status_to_code(503), "service_unavailable");
        assert_eq!(status_to_code(204), "bad_request", "Go's default arm");
    }

    #[test]
    fn body_is_the_envelope_with_a_trailing_newline_and_go_escaping() {
        let bytes = ApiError::bad_request("a<b").body_bytes("rid");
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "{\"error\":{\"code\":\"bad_request\",\"message\":\"a\\u003cb\",\"requestId\":\"rid\"}}\n"
        );
    }

    #[test]
    fn store_errors_map_like_map_store_error() {
        let forbidden = map_store_error(&StoreError::Forbidden);
        assert_eq!(
            (forbidden.status, forbidden.code, forbidden.message.as_str()),
            (403, "forbidden", "forbidden")
        );
        let last = map_store_error(&StoreError::LastOwner);
        assert_eq!((last.status, last.code), (409, "conflict"));
        let missing = map_store_error(&StoreError::NotFound);
        assert_eq!(
            (missing.status, missing.message.as_str()),
            (404, "not found")
        );
        let internal = map_store_error(&StoreError::Internal("boom".into()));
        assert_eq!(
            (internal.status, internal.message.as_str()),
            (500, "internal error")
        );
    }

    #[test]
    fn details_follow_request_id_with_sorted_keys_and_are_omitted_when_absent() {
        let details = BTreeMap::from([("requestedMinutes", 90), ("maxMinutes", 60)]);
        let error = ApiError::with_details(
            400,
            "meeting_duration_exceeds_plan",
            "Your current plan supports meetings up to 60 minutes.",
            details,
        );
        assert_eq!(
            String::from_utf8(error.body_bytes("rid")).unwrap(),
            "{\"error\":{\"code\":\"meeting_duration_exceeds_plan\",\"message\":\"Your current plan supports meetings up to 60 minutes.\",\"requestId\":\"rid\",\"details\":{\"maxMinutes\":60,\"requestedMinutes\":90}}}\n"
        );
        assert!(
            !String::from_utf8(ApiError::bad_request("x").body_bytes("r"))
                .unwrap()
                .contains("details")
        );
    }

    #[test]
    fn rate_limited_carries_retry_after() {
        let error = ApiError::rate_limited();
        assert_eq!((error.status, error.retry_after), (429, Some("60")));
    }
}
