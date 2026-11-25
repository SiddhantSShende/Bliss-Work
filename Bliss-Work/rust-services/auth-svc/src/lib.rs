//! auth-svc (Rust implementation of `services/auth-svc`, the identity keystone).
//!
//! Layout (legacy file -> module):
//!
//! | module | legacy |
//! |---|---|
//! | [`config`] | `app/config.py` |
//! | [`error`], [`validate`] | `app/errors.py`, pydantic request validation |
//! | [`keys`] | `app/security/keys.py` (Ed25519 signing, JWKS, access-token minting) |
//! | [`security`] | `app/security/auth_dep.py`, `origin.py`, `app/net.py` |
//! | [`password`] | `app/security/passwords.py` |
//! | [`tokens`] | `service.new_refresh_secret` / `sha256_bytes`, backup-code generator |
//! | [`service`] | `app/service.py` (users, sessions, refresh rotation, identities, lockout) |
//! | [`session_events`] | `routes/session_events.py`, `session_presentation.py` |
//! | [`audit`], [`pyjson`] | audit hash chain (`service.write_audit`, `verify_audit_chain`) |
//! | [`events`] | `app/events/*` (canonical events, outbox, poller, secret redaction) |
//! | [`authz_publish`], [`redisx`] | `app/authz_publish.py` (`authz:v:*`, `authz:ready`, `orgsusp:*`, pub/sub) |
//! | [`ratelimit`], [`middleware`] | `app/rate_limit.py`, `middleware.py`, `billing/suspension.py` |
//! | [`billing`] | `billing/state_machine.py` (incl. complimentary grants), `entitlement.py`, `policy.py` |
//! | [`complimentary`], [`clock`] | `billing/complimentary.py`, `jobs/grant_complimentary.py` (CLI), UTC micros arithmetic |
//! | [`billing_svc`], [`donation`] | `billing/billing_svc_client.py`, `billing/donation.py` (AEIV-hosted donations) |
//! | [`feed`], [`billing_sync`] | `billing/reconcile.py` (feed checkpoints, replay, donation reconciliation), `jobs/billing_sync.py` |
//! | [`captcha`], [`mfa`] | `routes/captcha_service.py` (validation), `mfa_service.py` (gate, pending token), `account_service` tokens |
//! | [`theme`] | `service.update_theme_prefs` / `update_custom_theme` |
//! | [`routes`] | `routes/jwks.py`, `auth.py` (partial), `sessions.py` |
//!
//! Also: `account`, `totp`, `rbac`, `members`, `routing` + `routing_workers` (placement, directory, consumer, reporter, notifications), `jobs`, `archive`
//! (audit archive/reconcile), `aeiv` (billing), `exemptions`; routes under `routes/` (`account`, `admin` (partial), `billing`, `internal`, `invites`,
//! `invites_batch`, `members`, `mfa`, `org`, `orgs`, `ownership`, `super_admin`).
//!
//! CAPTCHA: `GET /auth/captcha` + the PNG renderer are ported ([`captcha_image`], `ab_glyph` + bundled DejaVu Sans Bold).
//! The `/admin/v1/*` read models live in `adminsrc` (read-only telemetrydb/billingdb pools boundary), `admin_reads`, `admin_ops`, `routes::admin_reads`.
//!
//! STATUS: written without a compiler; never compiled or executed.

pub mod account;
pub mod admin_ops;
pub mod admin_reads;
pub mod adminsrc;
pub mod aeiv;
pub mod archive;
pub mod audit;
pub mod authz_publish;
pub mod billing;
pub mod billing_svc;
pub mod billing_sync;
pub mod captcha;
pub mod captcha_image;
pub mod clock;
pub mod complimentary;
pub mod config;
pub mod dbx;
pub mod donation;
pub mod error;
pub mod events;
pub mod exemptions;
pub mod feed;
pub mod jobs;
pub mod keys;
pub mod members;
pub mod mfa;
pub mod middleware;
pub mod password;
pub mod pyjson;
pub mod ratelimit;
pub mod rbac;
pub mod redisx;
pub mod routes;
pub mod routing;
pub mod routing_workers;
pub mod security;
pub mod service;
pub mod session_events;
pub mod state;
pub mod theme;
pub mod tokens;
pub mod totp;
pub mod validate;
