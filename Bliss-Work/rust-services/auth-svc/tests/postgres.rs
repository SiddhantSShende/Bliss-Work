//! Real-PostgreSQL integration tests for the Rust auth-svc (all `#[ignore = "needs PostgreSQL"]`: run with
//! `tests/run-postgres-tests.sh`, which starts a throwaway Postgres on an isolated network; never point the
//! `BLISS_TEST_AUTH_*` variables at a real database).
//!
//! These are the Rust counterparts of the legacy `services/auth-svc/tests/integration/*` suite, run against the UNCHANGED legacy
//! migrations: see `docs/migration/rust/auth-svc-integration-tests.md` for the mapping and what is not covered.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "postgres/auth.rs"]
mod auth;
#[path = "postgres/billing.rs"]
mod billing;
#[path = "postgres/common.rs"]
mod common;
#[path = "postgres/complimentary.rs"]
mod complimentary;
#[path = "postgres/donations.rs"]
mod donations;
#[path = "postgres/feed.rs"]
mod feed;
#[path = "postgres/helpers.rs"]
mod helpers;
#[path = "postgres/internal.rs"]
mod internal;
#[path = "postgres/isolation.rs"]
mod isolation;
#[path = "postgres/migrations.rs"]
mod migrations;
#[path = "postgres/outbox.rs"]
mod outbox;
#[path = "postgres/rbac.rs"]
mod rbac;
#[path = "postgres/sync_job.rs"]
mod sync_job;
