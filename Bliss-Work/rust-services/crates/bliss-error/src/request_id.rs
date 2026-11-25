//! The request id: where it comes from, and how error rendering finds it.
//!
//! Rules from the Python `RequestIDMiddleware`: accept the inbound `X-Request-Id` when it is
//! non-empty and at most 128 characters, otherwise mint a fresh UUID4 as 32 hex digits.
//! The id is carried in a task-local so any code that renders an error (or a log line) in the
//! request's task can read it without threading it through every signature.

use std::future::Future;

pub const HEADER: &str = "X-Request-Id";
pub const MAX_LEN: usize = 128;

tokio::task_local! {
    static CURRENT: String;
}

/// The id to use for a request: the inbound one if acceptable, else a fresh UUID4 (32 hex).
pub fn resolve(inbound: Option<&str>) -> String {
    match inbound {
        Some(v) if !v.is_empty() && v.chars().count() <= MAX_LEN => v.to_owned(),
        _ => new_id(),
    }
}

/// A fresh request id: a random (version 4) UUID as 32 lowercase hex digits (`uuid4().hex`).
///
/// A request id is a correlation aid, not a secret, so if the OS RNG is unavailable this falls
/// back to a time-and-counter id rather than failing the request.
pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        b[..8].copy_from_slice(&(nanos as u64).to_be_bytes());
        b[8..].copy_from_slice(&COUNTER.fetch_add(1, Ordering::Relaxed).to_be_bytes());
    }
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // RFC 4122 variant
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Run `fut` with `id` as the current request id.
pub async fn scope<F: Future>(id: String, fut: F) -> F::Output {
    CURRENT.scope(id, fut).await
}

/// The current request id, or `""` outside a request.
pub fn current() -> String {
    CURRENT.try_with(Clone::clone).unwrap_or_default()
}
