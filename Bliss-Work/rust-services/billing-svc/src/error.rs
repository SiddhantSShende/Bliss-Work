//! One error type for domain and handler code.
//!
//! Legacy has two kinds of failure and the split is preserved:
//!
//! * `HTTPException(status, detail)` -> [`Fail::Api`], rendered with the `{"error": {...}}` envelope
//!   (`app/errors.py::_http_exception_handler`);
//! * everything else (an exception nobody catches) -> any other variant, rendered as the generic
//!   `500 internal_error` envelope (`_unhandled_exception_handler`); the cause is logged, never sent.
//!
//! Domain-specific outcomes that legacy catches in ONE place and lets escape in others
//! ([`InsufficientCredits`], [`PaidAmountMismatch`], the Razorpay/FX errors) are variants here so each caller
//! chooses, exactly as each Python caller chose with its own `except`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::response::{IntoResponse, Response};
use bliss_db::DbError;
use bliss_error::ApiError;

use crate::log_event;
use crate::razorpay::RzError;

pub type Res<T> = Result<T, Fail>;

/// `ledger.InsufficientCreditsError`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("org {org_id} has {balance} credits, cannot debit {amount}")]
pub struct InsufficientCredits {
    pub org_id: String,
    pub balance: i64,
    pub amount: i64,
}

/// `purchase_settlement.PaidAmountMismatch`: the gateway's paid amount/currency does not match the stored
/// purchase. Callers must not grant credits.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("paid amount/currency mismatch: expected {expected_cents} {expected_currency} cents")]
pub struct PaidAmountMismatch {
    pub expected_cents: i64,
    pub expected_currency: String,
    pub paid_amount: Option<String>,
    pub paid_currency: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Fail {
    /// `HTTPException`: rendered as given.
    #[error("{0}")]
    Api(ApiError),
    #[error("database: {0}")]
    Db(DbError),
    #[error("{0}")]
    Insufficient(InsufficientCredits),
    #[error("{0}")]
    Mismatch(PaidAmountMismatch),
    /// `fx.FxUnavailableError`.
    #[error("fx unavailable: {0}")]
    Fx(String),
    #[error("razorpay: {0}")]
    Razorpay(RzError),
    /// A condition legacy would surface as an uncaught Python exception (bad id string handed to the
    /// driver, malformed gateway JSON, `ValueError`, ...).
    #[error("{0}")]
    Unexpected(String),
}

impl Fail {
    /// `HTTPException(status, detail)`.
    pub fn http(status: u16, detail: impl Into<String>) -> Self {
        Self::Api(ApiError::new(status, detail))
    }

    pub fn unexpected(message: impl Into<String>) -> Self {
        Self::Unexpected(message.into())
    }
}

impl From<ApiError> for Fail {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl From<DbError> for Fail {
    fn from(error: DbError) -> Self {
        Self::Db(error)
    }
}

impl From<sqlx::Error> for Fail {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(DbError::from(error))
    }
}

impl From<RzError> for Fail {
    fn from(error: RzError) -> Self {
        Self::Razorpay(error)
    }
}

impl From<InsufficientCredits> for Fail {
    fn from(error: InsufficientCredits) -> Self {
        Self::Insufficient(error)
    }
}

impl From<PaidAmountMismatch> for Fail {
    fn from(error: PaidAmountMismatch) -> Self {
        Self::Mismatch(error)
    }
}

impl From<Fail> for ApiError {
    fn from(fail: Fail) -> Self {
        match fail {
            Fail::Api(error) => error,
            other => {
                log_event!(error, "unhandled_exception", error = other.to_string());
                ApiError::internal()
            }
        }
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        ApiError::from(self).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_failures_keep_their_status_and_everything_else_is_a_generic_500() {
        let api: ApiError = Fail::http(409, "conflict text").into();
        assert_eq!(api.status(), 409);
        let other: ApiError = Fail::unexpected("boom with a secret").into();
        assert_eq!(other.status(), 500);
        let body = other.body("rid");
        assert_eq!(body["error"]["message"], "internal server error");
        assert!(!body.to_string().contains("secret"));
    }
}
