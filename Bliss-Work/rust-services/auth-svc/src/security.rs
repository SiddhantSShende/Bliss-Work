//! Request identity and request-level security for auth-svc.
//!
//! * [`verify_bearer`] (`security/auth_dep.verify_bearer`): bearer header -> [`Principal`] from VERIFIED claims
//!   only, with the legacy status codes and `detail` strings, which differ from the shared `bliss-auth` flow in two
//!   places (so this module re-composes the shared parts instead of calling `Authenticator`):
//!   `missing kid` (401, a token whose header has no truthy `kid` is refused even when one key is published) and
//!   `incomplete claims` (401). Order: `missing bearer token` -> header unreadable = `invalid token` -> `missing kid`
//!   -> JWKS unavailable 503 `auth keys unavailable` -> `unknown signing key` -> signature/claims `invalid token` ->
//!   `incomplete claims` -> authorization-version guard (`stale_authorization` 401, `organization_suspended` 403,
//!   `authorization_unavailable` 503; auth-svc configures `allow_admins`).
//! * [`Authed`], [`OrgAdmin`], [`SuperAdmin`] extractors (`get_principal`, `require_org_admin`, `require_super_admin`):
//!   reuse the principal the principal middleware cached, or verify now to produce the 401/503 envelope.
//! * [`enforce_origin`] (`security/origin.py`): CSRF defence-in-depth, 403 `cross-origin request rejected`.
//! * [`RequestCtx`] (`net.request_context`): client IP (rightmost-minus-hops `X-Forwarded-For`), user agent, request id.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::HeaderMap;
use axum::http::request::Parts;
use bliss_auth::jwks::KeyError;
use bliss_auth::jwt::{self, JwtError, LEEWAY_SECONDS};
use serde_json::{Map, Value};
use std::net::SocketAddr;

use crate::error::ApiErr;
use crate::state::AppState;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Principal {
    pub user_id: String,
    pub org_id: String,
    pub roles: Vec<String>,
    pub username: String,
    /// The `sid` claim (refresh-token family); `None` for tokens that carry no session.
    pub sid: Option<String>,
}

impl Principal {
    pub fn is_org_admin(&self) -> bool {
        self.roles.iter().any(|r| r == "org_admin")
    }
    pub fn is_super_admin(&self) -> bool {
        self.roles.iter().any(|r| r == "super_admin")
    }
}

/// What the principal middleware caches on the request: `Some(Principal)` when the token verified.
#[derive(Clone, Debug)]
pub struct CachedPrincipal(pub Option<Principal>);

pub async fn verify_bearer(
    state: &AppState,
    authorization: Option<&str>,
    method: &str,
    request_id: Option<&str>,
) -> Result<(Principal, Map<String, Value>), ApiErr> {
    let Some(authorization) = authorization.filter(|a| a.to_lowercase().starts_with("bearer "))
    else {
        return Err(ApiErr::unauthorized("missing bearer token"));
    };
    let token = authorization
        .split_once(' ')
        .map_or("", |(_, rest)| rest)
        .trim();
    let invalid = |reason: String| {
        tracing::info!(error = %reason, "jwt_verify_failed");
        ApiErr::unauthorized("invalid token")
    };

    let header = jwt::unverified_header(token).map_err(|e| invalid(e.to_string()))?;
    let kid = header.get("kid").filter(|v| bliss_authz::truthy(v));
    if kid.is_none() {
        return Err(ApiErr::unauthorized("missing kid"));
    }
    // The issuer holds its own public keys: no network round trip, no 503 from a failing self-call.
    let local = kid
        .and_then(Value::as_str)
        .and_then(|k| state.keys.verification_key(k));
    let key = if let Some(local) = local {
        local
    } else {
        match state.jwks.get_key(kid, request_id).await {
            Ok(Some(key)) => key,
            Ok(None) => return Err(ApiErr::unauthorized("unknown signing key")),
            Err(e @ (KeyError::CircuitOpen(_) | KeyError::Fetch(_))) => {
                tracing::warn!(error = %e, "jwks_unavailable");
                return Err(ApiErr::new(503, "auth keys unavailable"));
            }
        }
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let claims = jwt::decode(token, &key, &state.settings.jwt_issuer, LEEWAY_SECONDS, now)
        .map_err(|e| match e {
            JwtError::Malformed(m) | JwtError::Invalid(m) => invalid(m),
        })?;
    let sub = claims.get("sub").filter(|v| bliss_authz::truthy(v));
    let org_id = claims.get("org_id").filter(|v| bliss_authz::truthy(v));
    let (Some(sub), Some(org_id)) = (sub, org_id) else {
        return Err(ApiErr::unauthorized("incomplete claims"));
    };
    if let Err(e) = state.guard.check(&claims, method).await {
        tracing::warn!(reason = %e.reason, status = e.status_code(), "authz_rejected");
        return Err(ApiErr::new(e.status_code(), e.code()));
    }
    let roles = match claims.get("roles").filter(|v| bliss_authz::truthy(v)) {
        None => Vec::new(),
        Some(Value::Array(a)) => a.iter().map(bliss_authz::py_str).collect(),
        Some(other) => vec![bliss_authz::py_str(other)],
    };
    let principal = Principal {
        user_id: bliss_authz::py_str(sub),
        org_id: bliss_authz::py_str(org_id),
        roles,
        username: claims
            .get("username")
            .map(bliss_authz::py_str)
            .unwrap_or_default(),
        sid: claims
            .get("sid")
            .filter(|v| bliss_authz::truthy(v))
            .map(bliss_authz::py_str),
    };
    Ok((principal, claims))
}

/// `get_principal`: the cached principal, else verify now (producing the 401/503 envelope).
async fn resolve(parts: &Parts, state: &AppState) -> Result<Principal, ApiErr> {
    if let Some(CachedPrincipal(Some(p))) = parts.extensions.get::<CachedPrincipal>() {
        return Ok(p.clone());
    }
    let authorization = parts
        .headers
        .get("authorization")
        .and_then(|v| v.to_str().ok());
    let request_id = bliss_error::request_id::current();
    verify_bearer(
        state,
        authorization,
        parts.method.as_str(),
        Some(&request_id)
            .filter(|r| !r.is_empty())
            .map(String::as_str),
    )
    .await
    .map(|(p, _)| p)
}

pub struct Authed(pub Principal);

impl FromRequestParts<AppState> for Authed {
    type Rejection = ApiErr;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiErr> {
        resolve(parts, state).await.map(Authed)
    }
}

/// `require_org_admin`: 403 `org_admin role required`.
pub struct OrgAdmin(pub Principal);

impl FromRequestParts<AppState> for OrgAdmin {
    type Rejection = ApiErr;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiErr> {
        let p = resolve(parts, state).await?;
        if !p.is_org_admin() {
            return Err(ApiErr::forbidden("org_admin role required"));
        }
        Ok(OrgAdmin(p))
    }
}

/// `require_super_admin`: 403 `super_admin role required`.
pub struct SuperAdmin(pub Principal);

impl FromRequestParts<AppState> for SuperAdmin {
    type Rejection = ApiErr;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiErr> {
        let p = resolve(parts, state).await?;
        if !p.is_super_admin() {
            return Err(ApiErr::forbidden("super_admin role required"));
        }
        Ok(SuperAdmin(p))
    }
}

/// `app.net.client_ip`.
pub fn client_ip(headers: &HeaderMap, peer: Option<&SocketAddr>, hops: i64) -> String {
    if hops > 0
        && let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
    {
        let parts: Vec<&str> = xff
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let hops = hops as usize;
        if parts.len() >= hops {
            let candidate = parts[parts.len() - hops];
            if !candidate.is_empty() {
                return candidate.to_owned();
            }
        }
    }
    peer.map_or_else(|| "unknown".to_owned(), |p| p.ip().to_string())
}

/// `request_context(request)`: (ip, user_agent, request_id) for audit-log enrichment.
#[derive(Clone, Debug, Default)]
pub struct RequestCtx {
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub request_id: Option<String>,
}

impl FromRequestParts<AppState> for RequestCtx {
    type Rejection = ApiErr;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiErr> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0);
        let header = |name: &str| {
            parts
                .headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        Ok(Self {
            ip: Some(client_ip(
                &parts.headers,
                peer.as_ref(),
                state.settings.trusted_proxy_hops,
            )),
            user_agent: header("user-agent"),
            // `request.headers.get("x-request-id")`: the inbound header, not the minted id.
            request_id: header("x-request-id"),
        })
    }
}

// ── CSRF origin guard ────────────────────────────────────────────────────────

fn local_origin(v: &str) -> bool {
    if v.starts_with("app://") || v.starts_with("file://") {
        return true;
    }
    for scheme in ["http://", "https://"] {
        if let Some(rest) = v.strip_prefix(scheme) {
            for host in ["localhost", "127.0.0.1"] {
                if let Some(tail) = rest.strip_prefix(host) {
                    if tail.is_empty() {
                        return true;
                    }
                    if let Some(port) = tail.strip_prefix(':')
                        && !port.is_empty()
                        && port.chars().all(|c| c.is_ascii_digit())
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// `urlsplit(url).netloc.lower()`; `None` when empty.
fn netloc(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let netloc = rest[..end].to_lowercase();
    (!netloc.is_empty()).then_some(netloc)
}

fn origin_allowed(value: &str, web_origin: &str) -> bool {
    let v = value.trim();
    if v.is_empty() || v.eq_ignore_ascii_case("null") {
        return true;
    }
    if local_origin(v) {
        return true;
    }
    match (netloc(v), netloc(web_origin)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// `request_is_same_origin`: Origin takes precedence over Referer; neither = same-origin (non-browser).
pub fn request_is_same_origin(
    origin: Option<&str>,
    referer: Option<&str>,
    web_origin: &str,
) -> bool {
    let candidate = origin.or(referer);
    match candidate {
        None | Some("") => true,
        Some(c) => origin_allowed(c, web_origin),
    }
}

/// `enforce_origin` dependency: call first in handlers that declared it.
pub fn enforce_origin(headers: &HeaderMap, web_origin: &str) -> Result<(), ApiErr> {
    let get = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    if request_is_same_origin(get("origin"), get("referer"), web_origin) {
        Ok(())
    } else {
        Err(ApiErr::forbidden("cross-origin request rejected"))
    }
}

/// `security/content_type.py::require_json_content_type`: 415 (code `UNSUPPORTED_MEDIA_TYPE`) unless the media type is
/// `application/json` or `application/*+json` (parameters such as `; charset=utf-8` and case are ignored). FastAPI would
/// otherwise answer a form/text body with a 422 about a missing body.
pub fn require_json_content_type(headers: &HeaderMap) -> Result<(), ApiErr> {
    let ct = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let media = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let json = media == "application/json"
        || (media.starts_with("application/") && media.ends_with("+json"));
    if json {
        Ok(())
    } else {
        Err(ApiErr::domain(
            415,
            "UNSUPPORTED_MEDIA_TYPE",
            "request body must be application/json",
            None,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_guard_matches_legacy_cases() {
        let web = "https://app.example.com";
        assert!(request_is_same_origin(None, None, web));
        assert!(request_is_same_origin(Some("null"), None, web));
        assert!(request_is_same_origin(
            Some("https://app.example.com"),
            None,
            web
        ));
        assert!(request_is_same_origin(
            Some("http://localhost:5173"),
            None,
            web
        ));
        assert!(request_is_same_origin(Some("app://bliss"), None, web));
        assert!(!request_is_same_origin(
            Some("https://evil.example"),
            None,
            web
        ));
        assert!(!request_is_same_origin(
            Some("http://localhost.evil.com"),
            None,
            web
        ));
        // Origin wins over Referer.
        assert!(!request_is_same_origin(
            Some("https://evil.example"),
            Some("https://app.example.com/x"),
            web
        ));
        assert!(request_is_same_origin(
            None,
            Some("https://app.example.com/x"),
            web
        ));
    }

    #[test]
    fn client_ip_skips_hops_from_the_right() {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "9.9.9.9, 1.2.3.4".parse().expect("hv"));
        assert_eq!(client_ip(&h, None, 1), "1.2.3.4");
        assert_eq!(client_ip(&h, None, 2), "9.9.9.9");
        assert_eq!(client_ip(&h, None, 3), "unknown");
        assert_eq!(client_ip(&h, None, 0), "unknown");
    }
}
