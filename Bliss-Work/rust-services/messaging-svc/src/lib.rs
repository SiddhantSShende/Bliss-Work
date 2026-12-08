//! messaging-svc: Rust port (PARTIAL) of the Go service in `services/messaging-svc`. See
//! `docs/migration/rust/SERVICE_MIGRATIONS.md#messaging-svc` for the legacy map and exactly what is implemented, blocked
//! (BW2-03: `auth`, `crypto_boundary`) and remaining.
//!
//! STATUS: written without a compiler; never compiled or executed.

pub mod api;
pub mod apierror;
pub mod app;
pub mod auth;
pub mod calls_api;
pub mod calls_sweeper;
pub mod config;
pub mod consumer;
pub mod crypto_boundary;
pub mod events;
pub mod gojson;
pub mod http;
pub mod internal;
pub mod livekit;
pub mod maps;
pub mod media;
pub mod media_api;
pub mod meeting_limits;
pub mod metrics;
pub mod middleware;
pub mod outbox;
pub mod outbox_poller;
pub mod preview;
pub mod recurrence;
pub mod reqctx;
pub mod slog;
pub mod store;
pub mod task_projector;
