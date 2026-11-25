//! Errors with fixed, value-free text. The legacy services set SQLAlchemy's
//! `hide_parameters=True` because a failing statement's text can carry bound values
//! (a failed outbox INSERT would log the payload). Here no `DbError` ever formats a
//! bound value, a SQL statement, a connection URL or a server `DETAIL` line.

use sqlx::error::DatabaseError;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DbError {
    #[error("invalid {0}")]
    InvalidId(&'static str),
    #[error("database configuration: {0}")]
    Config(&'static str),
    /// Could not connect, the connection dropped, or the pool is shutting down.
    #[error("database unavailable")]
    Unavailable,
    /// No connection became free within the acquire timeout.
    #[error("database pool exhausted")]
    PoolExhausted,
    /// The connecting role bypasses RLS (superuser or BYPASSRLS), so tenant isolation
    /// would silently not apply.
    #[error("database role bypasses row-level security; refusing to run")]
    PrivilegedRole,
    /// A table that must enforce RLS does not (`ENABLE` + `FORCE` both required).
    #[error("row-level security is not enforced on table {0}")]
    RlsNotEnforced(String),
    /// `new row violates row-level security policy` (SQLSTATE 42501): a write for a tenant
    /// other than the one bound to the transaction.
    #[error("row-level security policy violation")]
    RlsViolation,
    #[error("unique constraint violated{}", fmt_constraint(.0))]
    UniqueViolation(Option<String>),
    #[error("foreign key constraint violated{}", fmt_constraint(.0))]
    ForeignKeyViolation(Option<String>),
    #[error("check constraint violated{}", fmt_constraint(.0))]
    CheckViolation(Option<String>),
    /// Serialization failure or deadlock: the whole transaction may be retried.
    #[error("transaction conflict; retry")]
    Retryable,
    /// Anything else, with only the SQLSTATE (never the message).
    #[error("database error{}", fmt_code(.0))]
    Other(Option<String>),
    #[error("migration {file}: {why}")]
    Migration { file: String, why: &'static str },
}

fn fmt_constraint(c: &Option<String>) -> String {
    c.as_ref().map(|c| format!(" ({c})")).unwrap_or_default()
}

fn fmt_code(c: &Option<String>) -> String {
    c.as_ref()
        .map(|c| format!(" (SQLSTATE {c})"))
        .unwrap_or_default()
}

impl DbError {
    /// True when retrying the same transaction can succeed.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Retryable | Self::PoolExhausted | Self::Unavailable
        )
    }
}

impl From<sqlx::Error> for DbError {
    fn from(e: sqlx::Error) -> Self {
        match &e {
            sqlx::Error::PoolTimedOut => Self::PoolExhausted,
            sqlx::Error::PoolClosed
            | sqlx::Error::Io(_)
            | sqlx::Error::Tls(_)
            | sqlx::Error::WorkerCrashed => Self::Unavailable,
            sqlx::Error::Database(db) => from_db(db.as_ref()),
            _ => Self::Other(None),
        }
    }
}

fn from_db(db: &dyn DatabaseError) -> DbError {
    let code = db.code().map(|c| c.into_owned());
    let constraint = db.constraint().map(str::to_owned);
    match code.as_deref() {
        Some("23505") => DbError::UniqueViolation(constraint),
        Some("23503") => DbError::ForeignKeyViolation(constraint),
        Some("23514") => DbError::CheckViolation(constraint),
        Some("40001" | "40P01") => DbError::Retryable,
        // 42501 is insufficient_privilege, which is also what RLS WITH CHECK raises.
        Some("42501") => DbError::RlsViolation,
        Some(c) if c.starts_with("08") || c.starts_with("57P") => DbError::Unavailable,
        other => DbError::Other(other.map(str::to_owned)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_fixed_and_value_free() {
        assert_eq!(
            DbError::PrivilegedRole.to_string(),
            "database role bypasses row-level security; refusing to run"
        );
        assert_eq!(
            DbError::UniqueViolation(Some("users_email_key".into())).to_string(),
            "unique constraint violated (users_email_key)"
        );
        assert_eq!(
            DbError::Other(Some("XX000".into())).to_string(),
            "database error (SQLSTATE XX000)"
        );
        assert_eq!(DbError::Other(None).to_string(), "database error");
    }

    #[test]
    fn pool_and_io_errors_map_to_retryable_kinds() {
        assert_eq!(
            DbError::from(sqlx::Error::PoolTimedOut),
            DbError::PoolExhausted
        );
        assert_eq!(DbError::from(sqlx::Error::PoolClosed), DbError::Unavailable);
        assert!(
            DbError::PoolExhausted.is_retryable()
                && DbError::Retryable.is_retryable()
                && !DbError::RlsViolation.is_retryable()
        );
        assert_eq!(
            DbError::from(sqlx::Error::RowNotFound),
            DbError::Other(None)
        );
    }
}
