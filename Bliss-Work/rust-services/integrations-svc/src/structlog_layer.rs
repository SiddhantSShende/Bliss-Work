//! `tracing` -> legacy structlog JSON lines.
//!
//! The legacy Python services print one JSON object per line through the shared structlog pipeline
//! (`services/shared/logging_setup`): attributes in call order, `event`, bound context (`request_id`), `level`
//! (`info`/`warning`/`error`/`debug`), `timestamp` (UTC ISO with microseconds), `ensure_ascii`, `", "`/`": "`
//! separators. `bliss_observability::log::render_structlog` reproduces those bytes, but the services log through
//! the `tracing` macros, whose default JSON formatter prints a different shape. This layer feeds every `tracing`
//! event through `bliss_observability::log::Logger::structlog`: the event message becomes `event`, each field an
//! attribute (numbers, booleans and strings keep their JSON type; everything else is its `Debug`/`Display` text).
//!
//! Not reproduced: uvicorn's access lines (plain text on stdout in the legacy), Python exception tracebacks
//! (`exception` key), and library log lines (aiokafka/sqlalchemy) that have no Rust counterpart.
//!
//! SERVICE-LOCAL COPY (also in sticky-svc). Intended home: `bliss-observability` (request in `docs/migration/rust/integrations-svc-migration.md (section "Merged record: integrations-svc REQUESTS (for the lead)")`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_observability::log::{Level, Logger, python_level_threshold};
use serde_json::{Number, Value};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::{Context, SubscriberExt as _};
use tracing_subscriber::util::SubscriberInitExt as _;

#[derive(Default)]
struct Fields {
    message: Option<String>,
    fields: Vec<(String, Value)>,
}

impl Fields {
    fn push(&mut self, field: &Field, value: Value) {
        self.fields.push((field.name().to_owned(), value));
    }
}

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let text = format!("{value:?}");
        if field.name() == "message" {
            self.message = Some(text);
        } else {
            self.push(field, Value::String(text));
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = Some(value.to_owned());
        } else {
            self.push(field, Value::String(value.to_owned()));
        }
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.push(field, Value::Number(value.into()));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.push(field, Value::Number(value.into()));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.push(field, Value::Bool(value));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.push(
            field,
            Number::from_f64(value).map_or(Value::Null, Value::Number),
        );
    }
}

pub struct StructlogLayer {
    logger: Logger,
}

impl StructlogLayer {
    pub fn new(python_threshold: i32) -> Self {
        Self {
            logger: Logger::structlog(python_threshold),
        }
    }
}

impl<S: Subscriber> Layer<S> for StructlogLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let level = match *event.metadata().level() {
            tracing::Level::ERROR => Level::Error,
            tracing::Level::WARN => Level::Warn,
            tracing::Level::INFO => Level::Info,
            _ => Level::Debug,
        };
        let mut visitor = Fields::default();
        event.record(&mut visitor);
        let message = visitor.message.unwrap_or_default();
        let fields: Vec<(&str, Value)> = visitor
            .fields
            .iter()
            .map(|(name, value)| (name.as_str(), value.clone()))
            .collect();
        self.logger.log(level, &message, &fields);
    }
}

/// `logging.getLevelName`-style threshold (10/20/30/40) as a `tracing` filter.
fn level_filter(threshold: i32) -> LevelFilter {
    match threshold {
        i32::MIN..=10 => LevelFilter::DEBUG,
        11..=20 => LevelFilter::INFO,
        21..=30 => LevelFilter::WARN,
        _ => LevelFilter::ERROR,
    }
}

/// Install the structlog-format subscriber. `log_level` is the legacy `LOG_LEVEL` value (any case; unknown => info).
pub fn init(log_level: &str) -> Result<(), String> {
    let threshold = python_level_threshold(log_level);
    tracing_subscriber::registry()
        .with(level_filter(threshold))
        .with(StructlogLayer::new(threshold))
        .try_init()
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_map_to_tracing_levels() {
        assert_eq!(level_filter(10), LevelFilter::DEBUG);
        assert_eq!(level_filter(20), LevelFilter::INFO);
        assert_eq!(level_filter(30), LevelFilter::WARN);
        assert_eq!(level_filter(40), LevelFilter::ERROR);
        assert_eq!(level_filter(50), LevelFilter::ERROR);
    }
}
