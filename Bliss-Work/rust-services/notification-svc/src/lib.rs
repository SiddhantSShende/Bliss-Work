//! notification-svc: the Rust port of the Go `services/notification-svc`.
//!
//! STATUS: written without a compiler; never compiled or executed.

pub mod access;
pub mod api;
pub mod config;
pub mod consumer;
pub mod events;
pub mod gojson;
pub mod orgadmins;
pub mod prune;
pub mod push;
pub mod repo;
pub mod rfc3339;
pub mod text;
pub mod topics;
