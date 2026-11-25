//! `verify_bearer`: bearer header -> verified identity, with the exact status codes and `detail`
//! strings of sticky-svc's `app/auth.py`.
//!
//! Order (each step's failure is the response):
//!
//! 1. no `Bearer ` header                          -> 401 `missing bearer token`
//! 2. header unreadable                            -> 401 `malformed token`
//! 3. JWKS unavailable (breaker open / fetch fails)-> 503 `auth keys unavailable`
//! 4. `kid` names no key                           -> 401 `unknown signing key`
//! 5. signature / alg / claims invalid             -> 401 `invalid token` (reason is logged, not returned)
//! 6. `sub` or `org_id` empty                      -> 401 `missing claims`
//! 7. authz-version guard                          -> 401 `stale_authorization`, 403 `organization_suspended`, 503 `authorization_unavailable`
//!
//! Identity comes from VERIFIED claims only.

use bliss_authz::{AuthzGuard, AuthzStore};
use serde_json::{Map, Value};

use crate::jwks::{JwksCache, JwksFetcher, KeyError};
use crate::jwt::{self, JwtError, LEEWAY_SECONDS};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Principal {
    pub user_id: String,
    pub org_id: String,
    pub roles: Vec<String>,
    pub username: String,
    pub session_id: Option<String>,
}

/// A refusal. `detail` is what the client sees; `reason` is for the server-side log only.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{status} {detail}")]
pub struct AuthFailure {
    pub status: u16,
    pub detail: String,
    pub reason: String,
}

impl AuthFailure {
    fn new(status: u16, detail: &str, reason: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.to_owned(),
            reason: reason.into(),
        }
    }
}

pub struct Authenticator<F, S> {
    pub jwks: JwksCache<F>,
    pub guard: AuthzGuard<S>,
    pub issuer: String,
    /// Unix seconds; tests inject a fixed clock.
    pub now: Box<dyn Fn() -> f64 + Send + Sync>,
}

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

impl<F: JwksFetcher, S: AuthzStore> Authenticator<F, S> {
    pub fn new(jwks: JwksCache<F>, guard: AuthzGuard<S>, issuer: impl Into<String>) -> Self {
        Self {
            jwks,
            guard,
            issuer: issuer.into(),
            now: Box::new(unix_now),
        }
    }

    /// `authorization` is the raw `Authorization` header (if any); `request_id` is forwarded to the
    /// JWKS fetch.
    pub async fn verify_bearer(
        &self,
        authorization: Option<&str>,
        method: &str,
        request_id: Option<&str>,
    ) -> Result<Principal, AuthFailure> {
        self.verify_bearer_with_claims(authorization, method, request_id)
            .await
            .map(|(principal, _)| principal)
    }

    /// As [`Self::verify_bearer`], but also returns the VERIFIED claim set, for services whose
    /// legacy `Principal` carries more than the common fields (integrations-svc reads `plan`).
    pub async fn verify_bearer_with_claims(
        &self,
        authorization: Option<&str>,
        method: &str,
        request_id: Option<&str>,
    ) -> Result<(Principal, Map<String, Value>), AuthFailure> {
        let Some(authorization) = authorization.filter(|a| a.to_lowercase().starts_with("bearer "))
        else {
            return Err(AuthFailure::new(
                401,
                "missing bearer token",
                "no bearer authorization header",
            ));
        };
        // `authorization.split(" ", 1)[1].strip()`
        let token = authorization
            .split_once(' ')
            .map_or("", |(_, rest)| rest)
            .trim();

        let header = jwt::unverified_header(token)
            .map_err(|e| AuthFailure::new(401, "malformed token", e.to_string()))?;
        let key = match self.jwks.get_key(header.get("kid"), request_id).await {
            Ok(Some(k)) => k,
            Ok(None) => {
                return Err(AuthFailure::new(
                    401,
                    "unknown signing key",
                    "kid matches no active key",
                ));
            }
            Err(e @ (KeyError::CircuitOpen(_) | KeyError::Fetch(_))) => {
                return Err(AuthFailure::new(
                    503,
                    "auth keys unavailable",
                    e.to_string(),
                ));
            }
        };

        let claims: Map<String, Value> =
            jwt::decode(token, &key, &self.issuer, LEEWAY_SECONDS, (self.now)()).map_err(|e| {
                match e {
                    JwtError::Malformed(m) | JwtError::Invalid(m) => {
                        AuthFailure::new(401, "invalid token", m)
                    }
                }
            })?;

        let sub = claims.get("sub").filter(|v| bliss_authz::truthy(v));
        let org_id = claims.get("org_id").filter(|v| bliss_authz::truthy(v));
        let (Some(sub), Some(org_id)) = (sub, org_id) else {
            return Err(AuthFailure::new(
                401,
                "missing claims",
                "sub or org_id missing",
            ));
        };

        self.guard
            .check(&claims, method)
            .await
            .map_err(|e| AuthFailure::new(e.status_code(), e.code(), e.reason.clone()))?;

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
            session_id: claims
                .get("sid")
                .filter(|value| bliss_authz::truthy(value))
                .map(bliss_authz::py_str),
        };
        Ok((principal, claims))
    }
}
