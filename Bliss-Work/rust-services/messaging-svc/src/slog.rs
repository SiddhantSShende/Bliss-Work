//! Process-wide Go `log/slog` JSON logger (the dialect operators and log pipelines already read from the Go
//! service), over `bliss_observability::log::Logger`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::OnceLock;

use bliss_observability::log::{Level, Logger};
use serde_json::Value;

static LOGGER: OnceLock<Logger> = OnceLock::new();

fn logger() -> &'static Logger {
    LOGGER.get_or_init(|| Logger::slog(Level::Info.slog_value()))
}

pub fn info(msg: &str, fields: &[(&str, Value)]) {
    logger().info(msg, fields);
}

pub fn warn(msg: &str, fields: &[(&str, Value)]) {
    logger().warn(msg, fields);
}

pub fn error(msg: &str, fields: &[(&str, Value)]) {
    logger().error(msg, fields);
}

#[macro_export]
macro_rules! slog_fields {
    ($($key:literal => $value:expr),* $(,)?) => {
        [$(($key, serde_json::json!($value))),*]
    };
}
