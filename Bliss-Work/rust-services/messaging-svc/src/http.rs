//! Small request helpers shared by the route modules (`validUUID`, the internal-token check, capped body reads,
//! Go-style query lookup, `pageParams`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::body::Body;
use axum::http::{HeaderMap, Request};
use uuid::Uuid;

use crate::apierror::ApiError;
use crate::middleware::{SMALL_BODY, read_capped};

/// `validUUID` (`uuid.Parse`): hyphenated, simple, braced and URN forms are accepted, like google/uuid.
pub fn valid_uuid(text: &str) -> Option<Uuid> {
    Uuid::parse_str(text).ok()
}

/// `internalAuthOK`: constant-time `X-Internal-Token` against `MESSAGING_INTERNAL_TOKEN`, fail closed when unset.
pub fn internal_ok(headers: &HeaderMap, expected: &str) -> Result<(), ApiError> {
    let provided = headers
        .get("x-internal-token")
        .and_then(|value| value.to_str().ok());
    if bliss_internal_auth::matches(provided, expected) {
        Ok(())
    } else {
        Err(ApiError::unauthorized("bad internal token"))
    }
}

/// Split a request into its headers, query pairs and the (capped) body bytes. An over-cap or unreadable body is an
/// empty slice, which every decode treats as `invalid body` (Go `MaxBytesReader` makes `Decode` fail).
pub async fn split(request: Request<Body>) -> (HeaderMap, Vec<(String, String)>, Vec<u8>) {
    let (parts, body) = request.into_parts();
    let query = parts.uri.query().map(parse_query).unwrap_or_default();
    let bytes = read_capped(body, SMALL_BODY).await.unwrap_or_default();
    (parts.headers, query, bytes)
}

/// `url.ParseQuery` (first value wins in `Query().Get`): `&`-separated, `+` is a space, `%XX` decoded.
pub fn parse_query(raw: &str) -> Vec<(String, String)> {
    raw.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len()
                && hex(bytes[index + 1]).is_some()
                && hex(bytes[index + 2]).is_some() =>
            {
                out.push(
                    hex(bytes[index + 1]).unwrap_or(0) * 16 + hex(bytes[index + 2]).unwrap_or(0),
                );
                index += 3;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `r.URL.Query().Get(key)`.
pub fn query_get<'a>(query: &'a [(String, String)], key: &str) -> &'a str {
    query
        .iter()
        .find(|(k, _)| k == key)
        .map_or("", |(_, v)| v.as_str())
}

pub const DEFAULT_MESSAGE_PAGE_SIZE: i64 = 50;
pub const MAX_MESSAGE_PAGE_SIZE: i64 = 100;

/// `limitParam`: a positive integer up to `max`, else the default.
pub fn limit_param(query: &[(String, String)], default: i64, max: i64) -> i64 {
    match query_get(query, "limit").parse::<i64>() {
        Ok(n) if n > 0 && n <= max => n,
        _ => default,
    }
}

/// `pageParams`: `beforeSeq` (non-negative, else 0) and the clamped limit.
pub fn page_params(query: &[(String, String)], default: i64, max: i64) -> (i64, i64) {
    let before = query_get(query, "beforeSeq")
        .parse::<i64>()
        .ok()
        .filter(|n| *n >= 0)
        .unwrap_or(0);
    (before, limit_param(query, default, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_parsing_matches_go() {
        let query = parse_query("orgId=o+1&userA=a%26b&userA=second&flag");
        assert_eq!(query_get(&query, "orgId"), "o 1");
        assert_eq!(query_get(&query, "userA"), "a&b", "first value wins");
        assert_eq!(query_get(&query, "flag"), "");
        assert_eq!(query_get(&query, "missing"), "");
    }

    #[test]
    fn page_params_clamp_like_go() {
        let query = parse_query("beforeSeq=-4&limit=500");
        assert_eq!(page_params(&query, 50, 100), (0, 50));
        let query = parse_query("beforeSeq=12&limit=7");
        assert_eq!(page_params(&query, 50, 100), (12, 7));
    }

    #[test]
    fn internal_token_fails_closed() {
        let mut headers = HeaderMap::new();
        assert!(internal_ok(&headers, "secret").is_err());
        headers.insert("x-internal-token", "secret".parse().unwrap());
        assert!(internal_ok(&headers, "secret").is_ok());
        assert!(
            internal_ok(&headers, "").is_err(),
            "an unset secret never accepts"
        );
    }

    #[test]
    fn uuid_forms() {
        assert!(valid_uuid("018f0000-0000-7000-8000-000000000000").is_some());
        assert!(valid_uuid("nope").is_none());
    }
}
