//! BW2-03 BOUNDARY: request authentication, a faithful shim over `bliss-auth` for the contract of the Go
//! `shared/jwtauth` verifier (`Verifier.Middleware`) that messaging-svc uses. NOT a redesign: refresh-token
//! rotation, reuse detection, token lifetime and the authz-version guard rules are untouched.
//!
//! Go contract reproduced (`services/shared/jwtauth/jwtauth.go`, `authzver.go`):
//! * the header must start with the case-SENSITIVE prefix `Bearer `; otherwise `401` with the body
//!   `{"error":"missing bearer token"}` written by `http.Error` (`text/plain; charset=utf-8`, `nosniff`, trailing `\n`);
//! * ANY verification failure (malformed, unknown `kid`, bad signature/issuer/expiry, JWKS unavailable, empty
//!   `sub`/`org_id`) is `401 {"error":"invalid token"}` (the Python-style `auth keys unavailable` 503 and
//!   `missing claims` details of `bliss-auth` are collapsed to it);
//! * guard rejection: status from `authzver.StatusCode` (401 `stale_authorization`, 403 `organization_suspended`,
//!   503 `authorization_unavailable`), body `{"error":"<code>"}`;
//! * the guard's metric service label is `go-http` and its fail-fast policy is `ProbeAfterWindow` (Go), so build the
//!   guard with `GuardOptions::new("go-http")` and the default policy (see `app::build_authenticator`);
//! * temporary `authdiag` info lines (method, path, request_id, bearer_present, status / parse_error /
//!   authz_rejected / auth_result), exactly the correlation fields BW2-03 step 1 needs. NEVER the token.
//!
//! BLOCKED (BW2-03 decision-form item 4): promoting this shim to production authentication is held until a captured
//! 401 is classified or the owner accepts the risk. Unproven: equivalence of `bliss-auth` (PyJWT semantics) with Go
//! `jwx` for `kid`-less tokens, the accepted algorithm set, `exp: 0`, and 30 s skew handling at the boundary.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::Request;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use bliss_auth::authenticate::{AuthFailure, Authenticator, Principal};
use bliss_auth::jwks::HttpJwksFetcher;
use bliss_redis::Redis;
use serde_json::json;

use crate::gojson::http_error;
use crate::{reqctx, slog};

pub type AuthFlow = Authenticator<HttpJwksFetcher, Redis>;

/// `jwtauth.Claims`: identity derived strictly from VERIFIED claims.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claims {
    pub user_id: String,
    pub org_id: String,
    pub username: String,
    pub roles: Vec<String>,
}

impl From<Principal> for Claims {
    fn from(principal: Principal) -> Self {
        Self {
            user_id: principal.user_id,
            org_id: principal.org_id,
            username: principal.username,
            roles: principal.roles,
        }
    }
}

/// The three guard codes `bliss-auth` forwards verbatim.
const GUARD_CODES: [&str; 3] = [
    "stale_authorization",
    "organization_suspended",
    "authorization_unavailable",
];

/// What the shim answers for a failure of `bliss-auth`: `(status, body)` of the Go `http.Error` literal.
pub fn map_failure(failure: &AuthFailure) -> (u16, String) {
    if GUARD_CODES.contains(&failure.detail.as_str()) {
        (
            failure.status,
            format!("{{\"error\":\"{}\"}}", failure.detail),
        )
    } else {
        (401, "{\"error\":\"invalid token\"}".to_owned())
    }
}

/// `strings.HasPrefix(authz, "Bearer ")` (case-sensitive, unlike `bliss-auth`'s own check).
pub fn has_bearer_prefix(authorization: Option<&str>) -> bool {
    authorization.is_some_and(|value| value.starts_with("Bearer "))
}

/// `Verifier.Middleware`: verified claims go into the request extensions, a refusal is answered immediately.
pub async fn middleware(
    State(auth): State<Arc<AuthFlow>>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let method = request.method().as_str().to_owned();
    let path = request.uri().path().to_owned();
    let request_id = request
        .headers()
        .get(reqctx::HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let authorization = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned);
    let diag = |fields: &[(&str, serde_json::Value)]| {
        let mut all = vec![
            ("method", json!(method)),
            ("path", json!(path)),
            ("request_id", json!(request_id)),
        ];
        all.extend(fields.iter().cloned());
        slog::info("authdiag", &all);
    };
    if !has_bearer_prefix(authorization.as_deref()) {
        diag(&[("bearer_present", json!(false)), ("status", json!(401))]);
        return http_error(401, "{\"error\":\"missing bearer token\"}");
    }
    let rid = (!request_id.is_empty()).then_some(request_id.as_str());
    match auth
        .verify_bearer(authorization.as_deref(), &method, rid)
        .await
    {
        Ok(principal) => {
            diag(&[
                ("bearer_present", json!(true)),
                ("auth_result", json!("ok")),
            ]);
            request.extensions_mut().insert(Claims::from(principal));
            next.run(request).await
        }
        Err(failure) => {
            let (status, body) = map_failure(&failure);
            if status == 401 && body.contains("invalid token") {
                diag(&[
                    ("bearer_present", json!(true)),
                    ("status", json!(401)),
                    ("parse_error", json!(true)),
                ]);
            } else {
                diag(&[
                    ("bearer_present", json!(true)),
                    ("authz_rejected", json!(failure.detail)),
                    ("status", json!(status)),
                ]);
            }
            http_error(status, &body)
        }
    }
}

/// Handler extractor helper: the claims the middleware stored (`auth.FromContext`). A route mounted outside the
/// middleware answers 401 rather than panicking.
pub fn claims_from(request_extensions: &axum::http::Extensions) -> Result<Claims, Response> {
    request_extensions
        .get::<Claims>()
        .cloned()
        .ok_or_else(|| http_error(401, "{\"error\":\"missing auth context\"}").into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(status: u16, detail: &str) -> AuthFailure {
        AuthFailure {
            status,
            detail: detail.to_owned(),
            reason: String::new(),
        }
    }

    #[test]
    fn bearer_prefix_is_case_sensitive() {
        assert!(has_bearer_prefix(Some("Bearer abc")));
        assert!(!has_bearer_prefix(Some("bearer abc")));
        assert!(!has_bearer_prefix(Some("Bearer")));
        assert!(!has_bearer_prefix(None));
    }

    #[test]
    fn every_verification_failure_is_invalid_token_and_guard_codes_keep_their_status() {
        for detail in [
            "malformed token",
            "unknown signing key",
            "invalid token",
            "missing claims",
        ] {
            assert_eq!(
                map_failure(&failure(401, detail)),
                (401, "{\"error\":\"invalid token\"}".to_owned())
            );
        }
        assert_eq!(
            map_failure(&failure(503, "auth keys unavailable")),
            (401, "{\"error\":\"invalid token\"}".to_owned()),
            "Go collapses a JWKS failure into a parse failure"
        );
        assert_eq!(
            map_failure(&failure(403, "organization_suspended")),
            (403, "{\"error\":\"organization_suspended\"}".to_owned())
        );
        assert_eq!(
            map_failure(&failure(503, "authorization_unavailable")),
            (503, "{\"error\":\"authorization_unavailable\"}".to_owned())
        );
        assert_eq!(
            map_failure(&failure(401, "stale_authorization")),
            (401, "{\"error\":\"stale_authorization\"}".to_owned())
        );
    }
}
