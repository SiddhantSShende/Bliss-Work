//! RFC 6238 TOTP exactly as pyotp 2.10 computes it (`routes/mfa_service.py`): HMAC-SHA1, 30 s step, 6 digits, base32 secrets
//! (32 characters from 20 random bytes, `pyotp.random_base32()`), a +/-1 step tolerance window, and the otpauth provisioning URI
//! `otpauth://totp/BlissWork:<quoted name>?secret=<S>&issuer=BlissWork`.
//!
//! [`matching_counter`] returns the LARGEST matching time-step counter in the window rather than a bool, which is what lets the
//! caller enforce monotonic anti-replay against `users.mfa_totp_last_counter`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use hmac::{Hmac, Mac};
use sha1::Sha1;

use crate::tokens;

pub const INTERVAL: u64 = 30;
pub const DIGITS: u32 = 6;
pub const VALID_WINDOW: i64 = 1;

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding.
pub fn base32_encode(bytes: &[u8]) -> String {
    let mut out = String::new();
    let (mut buffer, mut bits) = (0u32, 0u32);
    for b in bytes {
        buffer = (buffer << 8) | u32::from(*b);
        bits += 8;
        while bits >= 5 {
            out.push(B32[((buffer >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(B32[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// `base64.b32decode(secret, casefold=True)` after pyotp's padding: `None` where Python raises.
pub fn base32_decode(secret: &str) -> Option<Vec<u8>> {
    let trimmed = secret.trim_end_matches('=');
    let (mut buffer, mut bits) = (0u32, 0u32);
    let mut out = Vec::new();
    for c in trimmed.chars() {
        let upper = c.to_ascii_uppercase();
        let value = B32.iter().position(|b| *b as char == upper)? as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            out.push(((buffer >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
    }
    Some(out)
}

/// `pyotp.random_base32()`: 32 characters.
pub fn random_secret() -> Result<String, tokens::TokenError> {
    Ok(base32_encode(&tokens::random_bytes::<20>()?))
}

/// HOTP value for `counter` (RFC 4226), zero-padded to 6 digits.
pub fn hotp(key: &[u8], counter: u64) -> Option<String> {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).ok()?;
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0x0f) as usize;
    let code = (u32::from(digest[offset] & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    Some(format!(
        "{:0width$}",
        code % 10u32.pow(DIGITS),
        width = DIGITS as usize
    ))
}

/// `_totp_matching_counter` at an explicit Unix time (tests inject it).
pub fn matching_counter_at(secret: &str, code: &str, unix_seconds: u64) -> Option<u64> {
    let key = base32_decode(secret)?;
    let now_counter = (unix_seconds / INTERVAL) as i64;
    let mut found: Option<u64> = None;
    for offset in -VALID_WINDOW..=VALID_WINDOW {
        let counter = now_counter + offset;
        if counter < 0 {
            continue;
        }
        let counter = counter as u64;
        if let Some(expected) = hotp(&key, counter)
            && tokens::ct_eq(expected.as_bytes(), code.as_bytes())
            && found.is_none_or(|f| counter > f)
        {
            found = Some(counter);
        }
    }
    found
}

pub fn matching_counter(secret: &str, code: &str) -> Option<u64> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    matching_counter_at(secret, code, now)
}

/// `urllib.parse.quote` (safe = `/`).
fn quote(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `provisioning_uri(name=account_name, issuer_name="BlissWork")`.
pub fn otpauth_url(secret: &str, account_name: &str) -> String {
    format!(
        "otpauth://totp/BlissWork:{}?secret={secret}&issuer=BlissWork",
        quote(account_name)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 appendix B, SHA-1, secret "12345678901234567890": T=59 -> 94287082 (8 digits); the 6-digit value is its last 6 digits.
    #[test]
    fn rfc6238_vectors() {
        let key = b"12345678901234567890";
        assert_eq!(hotp(key, 59 / 30).as_deref(), Some("287082"));
        assert_eq!(hotp(key, 1_111_111_109 / 30).as_deref(), Some("081804"));
        assert_eq!(hotp(key, 1_234_567_890 / 30).as_deref(), Some("005924"));
    }

    #[test]
    fn base32_round_trip_and_casefold() {
        let secret = base32_encode(b"12345678901234567890");
        assert_eq!(secret, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(
            base32_decode(&secret.to_lowercase()).as_deref(),
            Some(&b"12345678901234567890"[..])
        );
        assert!(base32_decode("not base32!").is_none());
        assert_eq!(random_secret().expect("secret").len(), 32);
    }

    #[test]
    fn window_returns_the_largest_matching_counter() {
        let secret = base32_encode(b"12345678901234567890");
        let key = base32_decode(&secret).expect("key");
        let now = 1_111_111_109u64;
        let current = hotp(&key, now / 30).expect("code");
        assert_eq!(matching_counter_at(&secret, &current, now), Some(now / 30));
        let previous = hotp(&key, now / 30 - 1).expect("code");
        assert_eq!(
            matching_counter_at(&secret, &previous, now),
            Some(now / 30 - 1)
        );
        let far = hotp(&key, now / 30 - 5).expect("code");
        assert_eq!(matching_counter_at(&secret, &far, now), None);
        assert_eq!(matching_counter_at(&secret, "12", now), None);
    }

    #[test]
    fn otpauth_uri_matches_pyotp_shape() {
        assert_eq!(
            otpauth_url("ABC", "alice+x@example.com"),
            "otpauth://totp/BlissWork:alice%2Bx%40example.com?secret=ABC&issuer=BlissWork"
        );
    }
}
