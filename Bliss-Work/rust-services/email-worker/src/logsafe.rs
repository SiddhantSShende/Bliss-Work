//! Keeping addresses out of logs, and the address / header / filename sanitisers.
//!
//! Ports `app/log_safety.py` and the address and header helpers of `app/mailer.py`. Hand-written scanners
//! instead of regexes (no regex dependency, no `expect` on a constant pattern) with the legacy semantics:
//!
//! * `_EMAIL_IN_TEXT = [^\s<>"',;()]+@[^\s<>"',;()]+`: within each maximal run of non-delimiter characters a
//!   match exists iff an `@` sits at an index in `[1, len-2]`; the greedy match then spans the whole run.
//! * `_EMAIL_RE = ^[^@\s]+@[^@\s]+\.[^@\s]+$` on the stripped address.
//!
//! Differences: Rust `char::is_whitespace` vs Python `\s` / `str.strip` differ for a handful of control
//! characters (U+001C..U+001F); not relevant to real addresses.
//!
//! STATUS: written without a compiler; never compiled or executed.

use sha2::{Digest, Sha256};

fn hex_prefix(bytes: &[u8], chars: usize) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out.truncate(chars);
    out
}

/// `sha256(address.strip().lower())[:16]`: a stable opaque reference for correlating log lines.
pub fn recipient_ref(address: &str) -> String {
    let digest = Sha256::digest(address.trim().to_lowercase().as_bytes());
    hex_prefix(&digest, 16)
}

/// First 16 hex characters of SHA-256 over `text` (used for the DLQ `envelopeHash`).
pub fn sha256_hex16(text: &str) -> String {
    hex_prefix(&Sha256::digest(text.as_bytes()), 16)
}

fn is_delimiter(c: char) -> bool {
    c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ',' | ';' | '(' | ')')
}

/// Replace email-like runs with `<email>`.
pub fn redact_email_addresses(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if !run.is_empty() {
            let chars: Vec<char> = run.chars().collect();
            let n = chars.len();
            let hit = n >= 3 && (1..=n - 2).any(|i| chars[i] == '@');
            if hit {
                out.push_str("<email>");
            } else {
                out.push_str(run);
            }
            run.clear();
        }
    };
    for c in value.chars() {
        if is_delimiter(c) {
            flush(&mut run, &mut out);
            out.push(c);
        } else {
            run.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// `bool(address) and _EMAIL_RE.match(address.strip())`.
pub fn is_valid_email(address: &str) -> bool {
    if address.is_empty() {
        return false;
    }
    let s = address.trim();
    let mut parts = s.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if local.is_empty() || local.chars().any(char::is_whitespace) {
        return false;
    }
    if domain.is_empty() || domain.chars().any(char::is_whitespace) {
        return false;
    }
    let d: Vec<char> = domain.chars().collect();
    // a '.' with at least one character on each side
    d.len() >= 3 && (1..d.len() - 1).any(|i| d[i] == '.')
}

/// `_UNSAFE_IN_HEADER.sub(" ", value).strip()`.
pub fn safe_header(value: &str) -> String {
    value
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

const MAX_FILENAME: usize = 200;

/// A filename that cannot break, or inject, a header.
pub fn safe_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !matches!(*c, '\u{0}'..='\u{1f}' | '\u{7f}'))
        .collect();
    let cleaned = cleaned.trim().replace(['/', '\\'], "_");
    let cleaned: String = cleaned.chars().take(MAX_FILENAME).collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "attachment".to_owned()
    } else {
        cleaned.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_and_invalid_addresses() {
        for ok in ["a@b.co", " a@b.co ", "a.b+c@sub.example.org"] {
            assert!(is_valid_email(ok), "{ok}");
        }
        for bad in [
            "", " ", "a@b", "a@@b.co", "@b.co", "a@.co", "a@b.", "a b@c.de", "a@b c.de", "nobody",
        ] {
            assert!(!is_valid_email(bad), "{bad}");
        }
    }

    #[test]
    fn redaction_replaces_addresses_only() {
        assert_eq!(
            redact_email_addresses("550 5.1.1 <jane@x.com>: Recipient address rejected"),
            "550 5.1.1 <<email>>: Recipient address rejected"
        );
        assert_eq!(
            redact_email_addresses("smtp down for owner@example.com"),
            "smtp down for <email>"
        );
        assert_eq!(redact_email_addresses("no at sign here"), "no at sign here");
        assert_eq!(redact_email_addresses("a@"), "a@");
        assert_eq!(redact_email_addresses("@a"), "@a");
    }

    #[test]
    fn recipient_ref_is_16_hex_and_case_insensitive() {
        let r = recipient_ref(" Jane@X.com ");
        assert_eq!(r.len(), 16);
        assert_eq!(r, recipient_ref("jane@x.com"));
    }

    #[test]
    fn header_and_filename_sanitising() {
        assert_eq!(safe_header("a\r\nBcc: x"), "a  Bcc: x");
        assert_eq!(safe_filename("a/b\\c\r\n.txt"), "a_b_c.txt");
        assert_eq!(safe_filename("\r\n"), "attachment");
        assert_eq!(safe_filename(&"x".repeat(300)).len(), 200);
    }
}
