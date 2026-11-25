//! The service logger: Python `structlog` JSON lines (the dialect billing-svc's legacy process prints,
//! `app/logging_setup.py` -> `services/shared/logging_setup`), via `bliss_observability::log`.
//!
//! The request id bound to the current request task is added automatically by the logger, like
//! `structlog.contextvars.bind_contextvars(request_id=...)` in the legacy `RequestIDMiddleware`.
//! Shared crates (the outbox worker) log through `tracing`; `main` installs a `tracing` JSON subscriber
//! for those lines, so both families reach stdout.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::OnceLock;

use bliss_observability::log::{Logger, python_level_threshold};
use serde_json::Value;

static LOGGER: OnceLock<Logger> = OnceLock::new();

/// Install the process logger once (`LOG_LEVEL`, default `info`). Later calls are ignored.
pub fn init(level_name: &str) {
    let _ = LOGGER.set(Logger::structlog(python_level_threshold(level_name)));
}

pub fn debug(event: &str, fields: &[(&str, Value)]) {
    if let Some(logger) = LOGGER.get() {
        logger.debug(event, fields);
    }
}

pub fn info(event: &str, fields: &[(&str, Value)]) {
    if let Some(logger) = LOGGER.get() {
        logger.info(event, fields);
    }
}

pub fn warn(event: &str, fields: &[(&str, Value)]) {
    if let Some(logger) = LOGGER.get() {
        logger.warn(event, fields);
    }
}

pub fn error(event: &str, fields: &[(&str, Value)]) {
    if let Some(logger) = LOGGER.get() {
        logger.error(event, fields);
    }
}

/// `log_event!(info, "purchase_settlement_completed", purchase_id = id, credits = n)`.
/// Field values are anything `serde_json::json!` accepts.
#[macro_export]
macro_rules! log_event {
    ($level:ident, $event:expr $(, $key:ident = $value:expr)* $(,)?) => {
        $crate::logx::$level($event, &[$((stringify!($key), ::serde_json::json!($value))),*])
    };
}
