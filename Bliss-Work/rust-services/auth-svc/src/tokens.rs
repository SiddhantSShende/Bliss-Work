//! Opaque secrets and their storage form.
//!
//! Ports `service.new_refresh_secret` / `service.sha256_bytes` (`app/service.py`) and
//! `mfa_service.generate_backup_codes` (`app/routes/mfa_service.py`).
//!
//! Every single-use secret in auth-svc (refresh tokens, password-reset / email-verify / MFA-pending
//! `user_tokens`, invites, backup codes, CAPTCHA answers) is stored as the plain SHA-256 of the raw
//! secret's UTF-8 bytes (`bytea`). The raw secret is `secrets.token_urlsafe(32)`: 32 random bytes,
//! URL-safe base64 WITHOUT padding (43 characters). That format is observable (cookies, emailed
//! links) and must not change.
//!
//! NOT ported: the SQL that stores/consumes them (`user_tokens`, `refresh_tokens`, `invites`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    #[error("system randomness unavailable")]
    Entropy,
}

/// `N` bytes from the OS CSPRNG.
pub fn random_bytes<const N: usize>() -> Result<[u8; N], TokenError> {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).map_err(|_| TokenError::Entropy)?;
    Ok(buf)
}

/// Uniform integer in `0..n` (`secrets.randbelow`): rejection sampling on single bytes, so there
/// is no modulo bias. `n` must be in `1..=256`.
pub fn random_below(n: usize) -> Result<usize, TokenError> {
    debug_assert!((1..=256).contains(&n));
    let limit = 256 - (256 % n);
    loop {
        let b = random_bytes::<1>()?[0] as usize;
        if b < limit {
            return Ok(b % n);
        }
    }
}

/// `secrets.token_urlsafe(nbytes)` for 32 bytes: base64url, no padding, 43 characters.
pub fn encode_token_urlsafe(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// `service.new_refresh_secret()`.
pub fn new_secret() -> Result<String, TokenError> {
    Ok(encode_token_urlsafe(&random_bytes::<32>()?))
}

/// `service.sha256_bytes(raw)`: SHA-256 of the UTF-8 bytes.
pub fn sha256_bytes(raw: &str) -> [u8; 32] {
    let digest = Sha256::digest(raw.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Lower-case hex (`bytes.hex()`); used for the routing-directory invite key.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    out
}

/// One backup code: `secrets.token_hex(5)` split as `xxxxx-xxxxx` (11 characters).
pub fn new_backup_code() -> Result<String, TokenError> {
    let raw = hex(&random_bytes::<5>()?);
    Ok(format!("{}-{}", &raw[..5], &raw[5..]))
}

/// `BACKUP_CODE_COUNT`.
pub const BACKUP_CODE_COUNT: usize = 10;

/// `generate_backup_codes()`: ten codes. (Python does not de-duplicate; with 40 bits of entropy a
/// collision is astronomically unlikely and the `code_hash` UNIQUE constraint would surface it.)
pub fn new_backup_codes() -> Result<Vec<String>, TokenError> {
    (0..BACKUP_CODE_COUNT).map(|_| new_backup_code()).collect()
}

/// Constant-time equality of two byte strings (`secrets.compare_digest`): the comparison does not
/// short-circuit on the first differing byte. Length is not secret here (all inputs are fixed-size
/// digests or 6-digit codes).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_is_43_url_safe_chars() {
        let s = new_secret().unwrap();
        assert_eq!(s.len(), 43);
        assert!(!s.contains('='));
        assert!(
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
    }

    #[test]
    fn sha256_known_vector() {
        // SHA-256("abc")
        assert_eq!(
            hex(&sha256_bytes("abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn backup_codes_have_the_legacy_shape() {
        let codes = new_backup_codes().unwrap();
        assert_eq!(codes.len(), 10);
        for c in &codes {
            assert_eq!(c.len(), 11);
            assert_eq!(c.as_bytes()[5], b'-');
            assert!(
                c.bytes()
                    .enumerate()
                    .all(|(i, b)| i == 5 || b.is_ascii_hexdigit())
            );
            assert!(c.bytes().all(|b| !b.is_ascii_uppercase()));
        }
    }

    #[test]
    fn random_below_stays_in_range() {
        for _ in 0..200 {
            assert!(random_below(36).unwrap() < 36);
        }
    }

    #[test]
    fn ct_eq_behaves() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
    }
}
