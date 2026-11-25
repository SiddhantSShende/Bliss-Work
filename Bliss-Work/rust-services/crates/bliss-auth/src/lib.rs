//! Bearer-token verification.
//!
//! * [`jwt`]: an EdDSA (Ed25519) JWT verifier with the claim semantics of PyJWT 2.13 as the
//!   Python services use it (`algorithms=["EdDSA"]`, issuer check, 30 s leeway, `sub`/`exp`/`iat`
//!   required).
//! * [`resilience`]: the retry-with-backoff and consecutive-failure circuit breaker the JWKS
//!   fetch sits on (`services/shared/resilience`).
//! * [`jwks`]: the hardened JWKS cache (`services/shared/jwks_auth`): one refresh at a time, a
//!   cooldown on refreshes forced by an unknown `kid` (which is unauthenticated, caller-chosen
//!   input), retry and a breaker on the fetch.
//! * [`authenticate`]: the `verify_bearer` flow of sticky-svc's `app/auth.py`, ending in the
//!   authz-version guard (`bliss-authz`), with the exact status codes and `detail` strings.
//!
//! The whole flow is checked against the REAL `app.auth.verify_bearer` (PyJWT 2.13, JwksCache,
//! httpx, the authz guard on a real Redis) in `tests/python_parity.rs`; see the README for the
//! deliberate differences (all of them in the direction of rejecting more).

pub mod authenticate;
pub mod jwks;
pub mod jwt;
pub mod resilience;
