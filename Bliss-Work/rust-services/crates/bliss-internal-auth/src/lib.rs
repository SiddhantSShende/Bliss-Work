//! Constant-time comparison of the shared secret on `/internal/*` routes.
//!
//! Every service that exposes an internal route validates the caller's `X-Internal-Token` against
//! its OWN secret (so one leaked secret opens one service, not all). What is identical across the
//! Python and Go implementations, and therefore here, is the comparison:
//!
//! * **constant time** over the bytes (a stolen secret must not be discoverable by timing);
//! * **fail closed**: an unconfigured (empty) `expected` never means "accept anything", and a
//!   missing or empty `provided` is rejected before any comparison.
//!
//! The function returns a `bool` and no HTTP response: each service keeps its own status code
//! (403 for sticky-svc) and error body. Verified against the real Python and Go functions over
//! 2,324 pairs in `tests/legacy_parity.rs`.

use subtle::ConstantTimeEq;

/// The header that carries the secret.
pub const HEADER: &str = "X-Internal-Token";

/// `true` iff `provided` equals `expected`, both non-empty, in constant time.
///
/// (Lengths are not hidden, as in `hmac.compare_digest` and Go's `ConstantTimeCompare`: they
/// return early on a length mismatch.)
pub fn matches(provided: Option<&str>, expected: &str) -> bool {
    let provided = provided.unwrap_or("");
    if expected.is_empty() || provided.is_empty() {
        return false;
    }
    let (a, b) = (provided.as_bytes(), expected.as_bytes());
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fails_closed_on_every_empty_combination() {
        assert!(!matches(None, ""));
        assert!(!matches(Some(""), ""));
        assert!(
            !matches(Some("x"), ""),
            "an unset expected secret must never accept a caller"
        );
        assert!(!matches(None, "secret"));
        assert!(!matches(Some(""), "secret"));
    }

    #[test]
    fn equality_only() {
        assert!(matches(Some("secret"), "secret"));
        assert!(!matches(Some("secre"), "secret"));
        assert!(!matches(Some("secrets"), "secret"));
        assert!(!matches(Some("Secret"), "secret"));
        assert!(!matches(Some(" secret"), "secret"), "no trimming");
        assert!(matches(Some("p\u{e4}ss \u{1F511}"), "p\u{e4}ss \u{1F511}"));
    }
}
