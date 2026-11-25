//! EdDSA JWT verification with PyJWT 2.13's claim semantics.
//!
//! Strictness differences from PyJWT, all in the direction of rejecting more and all only
//! reachable by a token that is not byte-for-byte what auth-svc mints:
//! * base64url must be canonical (`A-Za-z0-9_-`, no padding, no junk characters, zero trailing
//!   bits); Python silently drops junk characters and accepts padding, which makes a signature
//!   segment malleable (the same signature in many spellings).
//! * `iat`/`nbf`/`exp` given as strings are parsed as ASCII integers only (Python's `int()` also
//!   accepts non-ASCII digits).
//! * Every claim-validation failure is a plain rejection. PyJWT lets a few odd claim shapes
//!   (`nbf: null`, `exp: Infinity`, a list) escape as `TypeError`/`OverflowError`, i.e. an
//!   unhandled 500; here they are a 401.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde_json::{Map, Value};

/// `Malformed` maps to the `malformed token` response (the header could not be read),
/// `Invalid` to `invalid token`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JwtError {
    #[error("{0}")]
    Malformed(String),
    #[error("{0}")]
    Invalid(String),
}

pub const LEEWAY_SECONDS: f64 = 30.0;

struct Parts<'a> {
    signing_input: &'a str,
    header: Map<String, Value>,
    payload: Vec<u8>,
    signature: Vec<u8>,
    b64_false: bool,
}

fn b64(s: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(s).ok()
}

/// PyJWT `_load`: split on the last `.` then the first, decode all three segments, parse the
/// header as a JSON object.
fn load(token: &str) -> Result<Parts<'_>, JwtError> {
    let m = |s: &str| JwtError::Malformed(s.to_owned());
    let (signing_input, sig_seg) = token
        .rsplit_once('.')
        .ok_or_else(|| m("Not enough segments"))?;
    let (header_seg, payload_seg) = signing_input
        .split_once('.')
        .ok_or_else(|| m("Not enough segments"))?;
    let header_bytes = b64(header_seg).ok_or_else(|| m("Invalid header padding"))?;
    let header = match serde_json::from_slice::<Value>(&header_bytes) {
        Ok(Value::Object(o)) => o,
        Ok(_) => return Err(m("Invalid header string: must be a json object")),
        Err(e) => return Err(JwtError::Malformed(format!("Invalid header string: {e}"))),
    };
    let b64_false = header.get("b64") == Some(&Value::Bool(false));
    let payload = if b64_false {
        if !payload_seg.is_empty() {
            return Err(m("Payload segment must be empty when 'b64' is false."));
        }
        Vec::new()
    } else {
        b64(payload_seg).ok_or_else(|| m("Invalid payload padding"))?
    };
    let signature = b64(sig_seg).ok_or_else(|| m("Invalid crypto padding"))?;
    Ok(Parts {
        signing_input,
        header,
        payload,
        signature,
        b64_false,
    })
}

/// PyJWT `_validate_headers`: `kid`, when present, must be a string; `crit`, when present, must be
/// a non-empty list of strings, each a supported extension (only `b64`) that is also in the header.
fn validate_headers(header: &Map<String, Value>) -> Result<(), JwtError> {
    let m = |s: &str| Err(JwtError::Malformed(s.to_owned()));
    if header.get("kid").is_some_and(|k| !k.is_string()) {
        return m("Key ID header parameter must be a string");
    }
    if let Some(crit) = header.get("crit") {
        let Some(list) = crit.as_array().filter(|l| !l.is_empty()) else {
            return m("Invalid 'crit' header: must be a non-empty list");
        };
        for ext in list {
            let Some(name) = ext.as_str() else {
                return m("Invalid 'crit' header: values must be strings");
            };
            if name != "b64" {
                return m(&format!("Unsupported critical extension: {name}"));
            }
            if !header.contains_key(name) {
                return m(&format!(
                    "Critical extension '{name}' is missing from headers"
                ));
            }
        }
    }
    Ok(())
}

/// The JOSE header of a token, read without verifying anything (PyJWT `get_unverified_header`).
pub fn unverified_header(token: &str) -> Result<Map<String, Value>, JwtError> {
    let parts = load(token)?;
    validate_headers(&parts.header)?;
    Ok(parts.header)
}

/// Python's `int(x)` for a JSON claim value; `None` where Python raises.
fn py_int(v: &Value) -> Option<i128> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .map(i128::from)
            .or_else(|| n.as_u64().map(i128::from))
            .or_else(|| {
                let f = n.as_f64()?;
                f.is_finite().then_some(f.trunc() as i128)
            }),
        Value::Bool(b) => Some(i128::from(*b)),
        Value::String(s) => bliss_authz::py_int(s),
        _ => None,
    }
}

fn present(payload: &Map<String, Value>, k: &str) -> bool {
    payload.get(k).is_some_and(|v| !v.is_null())
}

/// PyJWT `_validate_claims` for `require=[sub, exp, iat]`, issuer check, no audience expected.
fn validate_claims(
    payload: &Map<String, Value>,
    issuer: &str,
    leeway: f64,
    now: f64,
) -> Result<(), JwtError> {
    let bad = |s: &str| Err(JwtError::Invalid(s.to_owned()));
    for claim in ["sub", "exp", "iat"] {
        if !present(payload, claim) {
            return bad(&format!("Token is missing the \"{claim}\" claim"));
        }
    }
    if let Some(iat) = payload.get("iat") {
        let Some(iat) = py_int(iat) else {
            return bad("Issued At claim (iat) must be an integer.");
        };
        if iat as f64 > now + leeway {
            return bad("The token is not yet valid (iat)");
        }
    }
    if let Some(nbf) = payload.get("nbf") {
        let Some(nbf) = py_int(nbf) else {
            return bad("Not Before claim (nbf) must be an integer.");
        };
        if nbf as f64 > now + leeway {
            return bad("The token is not yet valid (nbf)");
        }
    }
    if let Some(exp) = payload.get("exp") {
        let Some(exp) = py_int(exp) else {
            return bad("Expiration Time claim (exp) must be an integer.");
        };
        if exp as f64 <= now - leeway {
            return bad("Signature has expired");
        }
    }
    match payload.get("iss") {
        None => return bad("Token is missing the \"iss\" claim"),
        Some(Value::String(s)) if s == issuer => {}
        Some(Value::String(_)) => return bad("Invalid issuer"),
        Some(_) => return bad("Payload Issuer (iss) must be a string"),
    }
    // The decoder expects no audience, so any truthy `aud` is refused.
    if payload.get("aud").is_some_and(bliss_authz::truthy) {
        return bad("Invalid audience");
    }
    if payload.get("sub").is_some_and(|v| !v.is_string()) {
        return bad("Subject must be a string");
    }
    if payload.get("jti").is_some_and(|v| !v.is_string()) {
        return bad("JWT ID must be a string");
    }
    Ok(())
}

/// Verify `token` against the Ed25519 public key `key` (32 raw bytes) and return its claims.
/// `now` is Unix seconds.
pub fn decode(
    token: &str,
    key: &[u8; 32],
    issuer: &str,
    leeway: f64,
    now: f64,
) -> Result<Map<String, Value>, JwtError> {
    let inv = |s: &str| JwtError::Invalid(s.to_owned());
    let parts = load(token).map_err(|e| JwtError::Invalid(e.to_string()))?;
    validate_headers(&parts.header).map_err(|e| JwtError::Invalid(e.to_string()))?;
    if parts.b64_false {
        return Err(inv("detached payload required"));
    }
    if parts.header.get("alg") != Some(&Value::String("EdDSA".to_owned())) {
        return Err(inv("The specified alg value is not allowed"));
    }
    if parts.signature.len() != 64
        || UnparsedPublicKey::new(&ED25519, key)
            .verify(parts.signing_input.as_bytes(), &parts.signature)
            .is_err()
    {
        return Err(inv("Signature verification failed"));
    }
    let payload = match serde_json::from_slice::<Value>(&parts.payload) {
        Ok(Value::Object(o)) => o,
        Ok(_) => return Err(inv("Invalid payload string: must be a json object")),
        Err(e) => return Err(JwtError::Invalid(format!("Invalid payload string: {e}"))),
    };
    validate_claims(&payload, issuer, leeway, now)?;
    Ok(payload)
}
