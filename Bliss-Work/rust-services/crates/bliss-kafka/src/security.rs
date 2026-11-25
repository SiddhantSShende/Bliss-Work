//! Kafka connection security from the environment: the contract of
//! `services/shared/kafkaauth` (Go).
//!
//! | Variable | Meaning |
//! |---|---|
//! | `KAFKA_SECURITY_PROTOCOL` | `PLAINTEXT` (default) / `SSL` / `SASL_PLAINTEXT` / `SASL_SSL`; trimmed, any case |
//! | `KAFKA_SASL_USERNAME`, `KAFKA_SASL_PASSWORD` | both required for a SASL protocol (not trimmed) |
//! | `KAFKA_SASL_MECHANISM` | `PLAIN` (default) / `SCRAM-SHA-256` / `SCRAM-SHA-512`; trimmed, any case |
//! | `KAFKA_SSL_CA_LOCATION` | PEM bundle of trusted CAs; unset means the system roots |
//!
//! Fail loudly, not open: a protocol that names SASL without credentials is a startup error, and
//! `PLAINTEXT` reads no credentials even if they are set, so a leftover password cannot make a
//! plaintext deployment look authenticated. Verified against the real legacy binary in
//! `tests/kafkaauth_matrix.rs`.

use std::fmt;

use bliss_config::{Env, go};
use rdkafka::ClientConfig;

/// A refusal to start. The message names variables, never secret values.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SecurityError(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Plaintext,
    Ssl,
    SaslPlaintext,
    SaslSsl,
}

impl Protocol {
    pub fn name(self) -> &'static str {
        match self {
            Protocol::Plaintext => "PLAINTEXT",
            Protocol::Ssl => "SSL",
            Protocol::SaslPlaintext => "SASL_PLAINTEXT",
            Protocol::SaslSsl => "SASL_SSL",
        }
    }
}

/// A validated security configuration. Secrets are never printed (`Debug` is hand-written).
#[derive(Clone)]
pub struct SecurityConfig {
    protocol: Protocol,
    ca_location: Option<String>,
    sasl_username: Option<String>,
    sasl_password: Option<String>,
    sasl_mechanism: Option<String>,
}

impl fmt::Debug for SecurityConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecurityConfig")
            .field("protocol", &self.protocol.name())
            .field("tls", &self.ca_location.is_some())
            .field("sasl_mechanism", &self.sasl_mechanism)
            .finish()
    }
}

impl SecurityConfig {
    /// No TLS, no SASL.
    pub fn plaintext() -> Self {
        Self {
            protocol: Protocol::Plaintext,
            ca_location: None,
            sasl_username: None,
            sasl_password: None,
            sasl_mechanism: None,
        }
    }

    pub fn from_env(env: &Env) -> Result<Self, SecurityError> {
        let raw = env.get("KAFKA_SECURITY_PROTOCOL").unwrap_or("");
        let upper = go::to_upper(go::trim_space(raw));
        let name = if upper.is_empty() {
            "PLAINTEXT".to_owned()
        } else {
            upper
        };
        let protocol = match name.as_str() {
            "PLAINTEXT" => return Ok(Self::plaintext()),
            "SSL" => Protocol::Ssl,
            "SASL_SSL" => Protocol::SaslSsl,
            "SASL_PLAINTEXT" => Protocol::SaslPlaintext,
            _ => {
                return Err(SecurityError(format!(
                    "kafkaauth: KAFKA_SECURITY_PROTOCOL={}; want one of PLAINTEXT, SSL, SASL_PLAINTEXT, SASL_SSL",
                    go_quote(&name)
                )));
            }
        };
        let ca_location = match protocol {
            Protocol::Ssl | Protocol::SaslSsl => Some(ca_location(env)?),
            _ => None,
        };
        let sasl = match protocol {
            Protocol::SaslSsl | Protocol::SaslPlaintext => Some(sasl_values(env)?),
            _ => None,
        };
        let (username, password, mechanism) = match sasl {
            Some((u, p, m)) => (Some(u), Some(p), Some(m)),
            None => (None, None, None),
        };
        Ok(Self {
            protocol,
            ca_location,
            sasl_username: username,
            sasl_password: password,
            sasl_mechanism: mechanism,
        })
    }

    pub fn protocol(&self) -> Protocol {
        self.protocol
    }

    /// The TLS configuration for the broker connections, if the protocol uses TLS.
    pub fn tls(&self) -> Option<&str> {
        self.ca_location.as_deref().filter(|ca| !ca.is_empty())
    }

    pub fn sasl(&self) -> Option<&str> {
        self.sasl_mechanism.as_deref()
    }

    pub fn apply_to(&self, config: &mut ClientConfig) {
        match self.protocol {
            Protocol::Plaintext => {
                config.set("security.protocol", "plaintext");
            }
            Protocol::Ssl => {
                config.set("security.protocol", "ssl");
            }
            Protocol::SaslPlaintext => {
                config.set("security.protocol", "sasl_plaintext");
            }
            Protocol::SaslSsl => {
                config.set("security.protocol", "sasl_ssl");
            }
        }
        if let Some(ca) = self.ca_location.as_deref().filter(|ca| !ca.is_empty()) {
            config
                .set("ssl.minimum.tls.version", "TLSv1.2")
                .set("ssl.ca.location", ca);
        }
        if let (Some(user), Some(pass), Some(mechanism)) = (
            &self.sasl_username,
            &self.sasl_password,
            &self.sasl_mechanism,
        ) {
            config
                .set("sasl.mechanisms", mechanism)
                .set("sasl.username", user)
                .set("sasl.password", pass);
        }
    }
}

fn sasl_values(env: &Env) -> Result<(String, String, String), SecurityError> {
    let user = env.get("KAFKA_SASL_USERNAME").unwrap_or("");
    let pass = env.get("KAFKA_SASL_PASSWORD").unwrap_or("");
    if user.is_empty() || pass.is_empty() {
        return Err(SecurityError("kafkaauth: KAFKA_SECURITY_PROTOCOL requests SASL but KAFKA_SASL_USERNAME/KAFKA_SASL_PASSWORD are not both set".to_owned()));
    }
    let raw = env.get("KAFKA_SASL_MECHANISM").unwrap_or("");
    let upper = go::to_upper(go::trim_space(raw));
    let mech = if upper.is_empty() {
        "PLAIN".to_owned()
    } else {
        upper
    };
    match mech.as_str() {
        "PLAIN" | "SCRAM-SHA-256" | "SCRAM-SHA-512" => Ok((user.to_owned(), pass.to_owned(), mech)),
        _ => Err(SecurityError(format!(
            "kafkaauth: KAFKA_SASL_MECHANISM={}; want one of PLAIN, SCRAM-SHA-256, SCRAM-SHA-512",
            go_quote(&mech)
        ))),
    }
}

/// System roots unless `KAFKA_SSL_CA_LOCATION` names a PEM bundle (a private CA). TLS 1.2 or
/// newer, like the Go config's `MinVersion: tls.VersionTLS12`.
fn ca_location(env: &Env) -> Result<String, SecurityError> {
    let ca_path = env.get("KAFKA_SSL_CA_LOCATION").unwrap_or("");
    if ca_path.is_empty() {
        Ok(String::new())
    } else {
        let pem = std::fs::read(ca_path).map_err(|e| {
            SecurityError(format!(
                "kafkaauth: read KAFKA_SSL_CA_LOCATION: {}",
                os_error_text(ca_path, &e)
            ))
        })?;
        if !pem
            .windows(b"-----BEGIN CERTIFICATE-----".len())
            .any(|w| w == b"-----BEGIN CERTIFICATE-----")
        {
            return Err(SecurityError(format!(
                "kafkaauth: KAFKA_SSL_CA_LOCATION {ca_path}: no certificates parsed"
            )));
        }
        Ok(ca_path.to_owned())
    }
}

/// Go's `*PathError` text for `os.ReadFile`: `open <path>: <reason>`, or `read <path>: <reason>`
/// when the open succeeded but reading failed (a directory).
fn os_error_text(path: &str, e: &std::io::Error) -> String {
    const EISDIR: i32 = 21;
    if e.raw_os_error() == Some(EISDIR) {
        return format!("read {path}: is a directory");
    }
    let reason = match e.kind() {
        std::io::ErrorKind::NotFound => "no such file or directory".to_owned(),
        std::io::ErrorKind::PermissionDenied => "permission denied".to_owned(),
        _ => e.to_string().to_lowercase(),
    };
    format!("open {path}: {reason}")
}

/// Go's `%q` (`strconv.Quote`): double-quoted, `\"`, `\\`, `\a\b\f\n\r\t\v`, other control
/// characters as `\xNN`, non-printable code points as `\uNNNN` / `\UNNNNNNNN`; printable Unicode
/// as is. "Printable" is approximated for the exotic ranges (format characters and Unicode
/// spaces are escaped; unassigned code points are assumed printable).
pub fn go_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{b}' => out.push_str("\\v"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if is_go_printable(c) => out.push(c),
            c if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push('"');
    out
}

fn is_go_printable(c: char) -> bool {
    let u = c as u32;
    if u < 0x80 {
        return (0x20..0x7f).contains(&u);
    }
    if c.is_control() || (c.is_whitespace() && c != ' ') {
        return false;
    }
    !matches!(u,
        0x00ad | 0x0600..=0x0605 | 0x061c | 0x06dd | 0x070f | 0x180e | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2064 | 0x2066..=0x206f
        | 0xd800..=0xdfff | 0xe000..=0xf8ff | 0xfeff | 0xfff9..=0xfffb | 0xf0000..=0x10ffff | 0xe0001 | 0xe0020..=0xe007f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::from_pairs(pairs.iter().copied())
    }

    #[test]
    fn go_quote_matches_go_for_ascii_and_latin1() {
        assert_eq!(go_quote("PLAINTEXT"), "\"PLAINTEXT\"");
        assert_eq!(
            go_quote("a\"b\\c\n\t\u{7}\u{1}\u{7f}"),
            "\"a\\\"b\\\\c\\n\\t\\a\\x01\\x7f\""
        );
        assert_eq!(go_quote("caf\u{e9}"), "\"caf\u{e9}\"");
        assert_eq!(go_quote("a\u{a0}b"), "\"a\\u00a0b\"");
        assert_eq!(go_quote("\u{200b}"), "\"\\u200b\"");
        assert_eq!(go_quote("\u{1F600}"), "\"\u{1F600}\"");
    }

    #[test]
    fn plaintext_ignores_credentials() {
        let c = SecurityConfig::from_env(&env(&[
            ("KAFKA_SASL_USERNAME", "u"),
            ("KAFKA_SASL_PASSWORD", "p"),
            ("KAFKA_SASL_MECHANISM", "garbage"),
        ]))
        .unwrap();
        assert_eq!(c.protocol(), Protocol::Plaintext);
        assert!(c.sasl().is_none() && c.tls().is_none());
    }

    #[test]
    fn debug_never_prints_the_password() {
        let c = SecurityConfig::from_env(&env(&[
            ("KAFKA_SECURITY_PROTOCOL", "sasl_plaintext"),
            ("KAFKA_SASL_USERNAME", "alice"),
            ("KAFKA_SASL_PASSWORD", "hunter2-secret"),
        ]))
        .unwrap();
        let shown = format!("{c:?}");
        assert!(
            !shown.contains("hunter2") && !shown.contains("alice"),
            "{shown}"
        );
        assert!(shown.contains("PLAIN"));
    }
}
