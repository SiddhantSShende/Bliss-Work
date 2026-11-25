//! Logging and metrics that keep the legacy services' wire formats.
//!
//! Operators, log pipelines and Prometheus alert rules were written against what the Go and
//! Python services print, so a Rust service must print the same thing:
//!
//! * [`log`]: one JSON object per line on stdout, in either dialect: Go `log/slog`
//!   (`time`, `level` upper-case, `msg`, then attributes) or Python `structlog` (attributes,
//!   `event`, context such as `request_id`, `level` lower-case, `timestamp`; `ensure_ascii`,
//!   `", "` / `": "` separators, Python float `repr`).
//! * [`metrics`]: Prometheus text exposition 0.0.4 with the legacy metric names.
//! * [`time`]: UTC time formatting for both dialects.
//!
//! Every byte of both dialects is checked against the REAL `log/slog` handler (Go 1.26) and the
//! REAL structlog pipeline (the legacy images) in `tests/golden.rs`.
//!
//! Not here: OpenTelemetry tracing. The legacy sticky-relay has none; sticky-svc's `tracing.py`
//! is ported with sticky-svc, when there is something to export to verify against.

pub mod log;
pub mod metrics;
pub mod time;

mod gojson;
mod pyjson;
mod shortest;

/// Python's `repr(float)` (`1e+16`, `1e-05`, `1.0`, `-0.0`): for code that must render a number
/// the way a Python service's `str()` / `json.dumps` would.
pub fn python_float_repr(f: f64) -> String {
    pyjson::float_repr(f)
}
