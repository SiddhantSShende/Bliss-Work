//! `GET /auth/captcha` (`routes/captcha.py`): mint a fresh CAPTCHA challenge for login / registration.
//!
//! No authentication (both callers are pre-session) and no CSRF guard (a GET that sets no cookie: CSRF matters for
//! cookie-bearing state changes, not for handing out a public, single-use, short-lived challenge). Rate-limited per IP by the
//! generic sensitive limiter (`ratelimit::sensitive_rule`, `CAPTCHA_RATE_LIMIT_PER_MINUTE`), not a second limiter.
//!
//! Query: `replaces` (optional, at most 64 characters): the id of the challenge a refresh is replacing; it is invalidated.
//! Response 200: `{"captchaId", "captchaImage": "data:image/png;base64,...", "expiresIn": <seconds>}` with
//! `Cache-Control: no-store` (a one-time challenge is never cached). Too-long `replaces` is the FastAPI 422 envelope.
//!
//! STATUS: compiled and unit-tested (query validation, response shape); the handler itself needs the assembled-stack suite.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderName, Uri, header};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::captcha;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::routes::auth::query_pairs;
use crate::state::AppState;

/// `replaces: str | None = Query(default=None, max_length=64)`.
pub fn replaces_param(uri: &Uri) -> ApiResult<Option<String>> {
    match query_pairs(uri).into_iter().find(|(k, _)| k == "replaces") {
        None => Ok(None),
        Some((_, v)) if v.chars().count() > 64 => Err(ApiErr::validation(vec![FieldIssue::new(
            "string_too_long",
            &["query", "replaces"],
            "String should have at most 64 characters",
        )])),
        Some((_, v)) => Ok(Some(v)),
    }
}

pub fn challenge_body(captcha_id: &str, png: &[u8], expires_in: i64) -> Value {
    json!({
        "captchaId": captcha_id,
        "captchaImage": format!("data:image/png;base64,{}", STANDARD.encode(png)),
        "expiresIn": expires_in,
    })
}

pub async fn get_captcha(
    State(state): State<AppState>,
    uri: Uri,
) -> ApiResult<([(HeaderName, &'static str); 1], Json<Value>)> {
    let replaces = replaces_param(&uri)?;
    let (captcha_id, png, ttl) =
        captcha::generate_challenge(&state.settings, &state.captcha, replaces.as_deref()).await?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(challenge_body(&captcha_id, &png, ttl)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uri(q: &str) -> Uri {
        format!("/auth/captcha{q}").parse().expect("uri")
    }

    #[test]
    fn replaces_is_optional_and_capped_at_64_characters() {
        assert_eq!(replaces_param(&uri("")).expect("none"), None);
        assert_eq!(
            replaces_param(&uri("?replaces=abc")).expect("some"),
            Some("abc".to_owned())
        );
        assert!(replaces_param(&uri(&format!("?replaces={}", "a".repeat(64)))).is_ok());
        let err =
            replaces_param(&uri(&format!("?replaces={}", "a".repeat(65)))).expect_err("too long");
        assert_eq!(err.status, 422);
    }

    #[test]
    fn body_has_exactly_the_legacy_dto_fields_in_order() {
        let body = challenge_body("id-1", &[1, 2, 3], 300).to_string();
        assert_eq!(
            body,
            r#"{"captchaId":"id-1","captchaImage":"data:image/png;base64,AQID","expiresIn":300}"#
        );
    }
}
