//! The request id (`internal/middleware/requestid.go`): the inbound `X-Request-Id` when it is non-empty and at
//! most 128 BYTES (Go `len(rid)`), otherwise a fresh UUID (`uuid.NewString()`, hyphenated). Echoed on the response
//! and carried in a task-local so the error envelope and the log lines of the request's task can read it.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::future::Future;

pub const HEADER: &str = "x-request-id";

tokio::task_local! {
    static CURRENT: String;
}

/// `RequestID`: accept the client's id (non-empty, at most 128 bytes) or mint a UUID.
pub fn resolve(inbound: Option<&str>) -> String {
    match inbound {
        Some(value) if !value.is_empty() && value.len() <= 128 => value.to_owned(),
        _ => uuid::Uuid::new_v4().to_string(),
    }
}

pub async fn scope<F: Future>(id: String, future: F) -> F::Output {
    CURRENT.scope(id, future).await
}

/// `RequestIDFromContext`: `""` outside a request.
pub fn current() -> String {
    CURRENT.try_with(Clone::clone).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_reasonable_id_and_mints_otherwise() {
        assert_eq!(resolve(Some("abc")), "abc");
        assert_eq!(resolve(Some(&"x".repeat(128))).len(), 128);
        assert_eq!(
            resolve(Some(&"x".repeat(129))).len(),
            36,
            "over 128 bytes -> a fresh UUID"
        );
        assert_eq!(resolve(Some("")).len(), 36);
        assert_eq!(resolve(None).len(), 36);
    }

    #[tokio::test]
    async fn the_id_is_visible_inside_the_scope_only() {
        assert_eq!(current(), "");
        assert_eq!(
            scope("rid-1".to_owned(), async { current() }).await,
            "rid-1"
        );
    }
}
