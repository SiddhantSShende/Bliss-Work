//! Compile-time switches that reproduce the LEGACY behaviour of the accepted differences awaiting an owner
//! decision (`docs/migration/rust/OWNER_DECISIONS_REGISTER.md (section "Merged record: D-I1 .. D-I10: integrations-svc accepted differences (decision records)")`). Every switch is `false`: the Rust default is
//! unchanged until the owner decides. They are constants, not configuration: there is no environment variable or
//! flag, so nothing can flip them in a deployment by accident; deciding means editing one line and rebuilding.
//!
//! Not switchable here (see the decision record): D-I3 (arrival order, not a contract), D-I4 (reproducing it would make
//! `/healthz` and `/readyz` fail while Redis is down), D-I5 (hyper rejects an invalid `Content-Length` before any
//! middleware runs), D-I6 (needs a KMS KEK provider in `bliss-crypto`), D-I8 (see `trace.rs`: already follows the
//! legacy switch `OTEL_EXPORTER_OTLP_ENDPOINT`), D-I9 (`workers::ORG_CONSUMER_LEGACY_OFFSET_RESET`), D-I10 (nothing to port).
//!
//! STATUS: written without a compiler; never compiled or executed.

/// D-I1: `DELETE /api/v1/integrations/{id}` (and the literal `.../app-credentials`) with a non-UUID id answers an
/// unhandled-exception 500 (`internal_error`) instead of 404 `connection not found`. The legacy 500 additionally
/// skips the security-header and CORS middleware (it is raised past them); only status and body are reproduced.
pub const D_I1_NON_UUID_CONNECTION_ID_IS_500: bool = false;

/// D-I2: slowapi stamps `Retry-After` (seconds to the end of the current window) on every non-429 response.
/// Rust sends it only on 429. The value here is computed from Rust's clock-aligned window, so it is the right
/// header with an approximate number (the legacy window starts at the caller's first hit).
pub const D_I2_RETRY_AFTER_ON_SUCCESS: bool = false;

/// D-I7: an `org_id`/`sub` claim that is not a UUID answers a database-error 500 instead of 401 `missing claims`.
pub const D_I7_INVALID_CLAIM_UUID_IS_500: bool = false;
