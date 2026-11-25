//! auth-svc (Rust port, decision-independent pieces only).
//!
//! Ports of `services/auth-svc/app/**` (Python/FastAPI). This crate deliberately contains NO
//! HTTP server, database access, Kafka client or Redis client yet: auth-svc is the LAST service
//! in the dependency order (JWT `aud` handling, D-04 audit-role provisioning, D-07 integral-float
//! `av`, BW2-03 refresh/401 classification are all open), so only logic that is the same under
//! every possible answer to those questions is written here, as pure, unit-testable functions:
//!
//! * [`password`] - Argon2id hashing/verification compatible with argon2-cffi 23.1 hashes, the
//!   password policy, the constant-time "dummy verify".
//! * [`tokens`] - opaque secrets (refresh / reset / invite), their SHA-256 storage form, backup codes.
//! * [`totp`] - RFC 6238 TOTP exactly as pyotp 2.10 computes it, the replay-safe counter rule,
//!   otpauth URIs, base32 secrets.
//! * [`captcha`] - alphabet, answer hashing, attempt accounting, platform exemption.
//! * [`config`] - `Settings` (pydantic-settings semantics) with the production safety refusals.
//! * [`validate`] / [`dto`] - request validation producing pydantic-shaped field errors (never
//!   echoing the input) and the response DTOs.
//! * [`events`] - `auth.events` / `routing.events.v1` envelope and every event builder, plus the
//!   secret-stripping rule applied before Kafka.
//! * [`audit`] - the hash-chained audit entry hash, canonical meta JSON, chain verification.
//! * [`authz_publish`] - Redis `authz:v:*` / `orgsusp:*` key layout, the set-if-newer script and the
//!   pure reconciliation planning (no Redis client).
//! * [`jwt`] - access-token claim construction exactly as `security/keys.py` builds it and the
//!   JWKS document, behind a [`jwt::TokenSigner`] seam. NO audience claim is emitted: that
//!   decision is open and is not made here.
//! * [`session`] - the refresh-rotation / reuse-detection / lockout / MFA-gate decisions as pure
//!   functions over facts the (future) data layer reads.
//! * [`rbac`] - member-mutation and admin-governance rules, domain error envelope.
//! * [`billing`] - the AEIV subscription state machine and contract signing primitives.
//! * [`routing`] - cross-site routing decision and routing events.
//! * [`presentation`], [`rate_limit`], [`origin`], [`suspension`], [`errors`] - small HTTP-edge rules.
//!
//! NOT ported here (see docs/migration/rust/auth-svc-migration.md): every SQL statement, every
//! HTTP route, the outbox poller, the Kafka routing consumer, the CAPTCHA image renderer (PIL),
//! the admin panel read models, the AEIV HTTP client and the purge/prune jobs.
//!
//! STATUS: written without a compiler; never compiled or executed.

pub mod audit;
pub mod authz_publish;
pub mod billing;
pub mod captcha;
pub mod config;
pub mod dto;
pub mod errors;
pub mod events;
pub mod jwt;
pub mod origin;
pub mod password;
pub mod presentation;
pub mod rate_limit;
pub mod rbac;
pub mod routing;
pub mod session;
pub mod suspension;
pub mod tokens;
pub mod totp;
pub mod validate;
