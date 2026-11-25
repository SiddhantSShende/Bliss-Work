//! Environment configuration, with the parsing rules of the service being replaced.
//!
//! The two legacy families disagree, and a port must keep the family's behaviour or an
//! existing deployment's variables mean something different:
//!
//! * [`go`]: Go services (`internal/config`): never fail; an unset, empty or invalid value
//!   silently becomes the default (`strconv.Atoi`, `n > 0`); a flag is on only for the exact
//!   string `true`. Verified by running the real Go `sticky-relay` under 85 env values.
//! * [`py`]: Python services (`pydantic-settings`): names match case-insensitively; a value of
//!   the wrong type FAILS startup (even an empty one); production refuses insecure settings
//!   with a fixed message. Verified against pydantic-settings 2.7.1 / pydantic 2.10.4.
//!
//! Values are never echoed in errors or warnings (a mistyped secret must not reach a log).

mod env;
pub mod go;
pub mod py;

pub use env::Env;

/// Why configuration was refused. Names the variables, never their values.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ConfigError {
    message: String,
    problems: Vec<String>,
}

impl ConfigError {
    pub(crate) fn new(header: &str, problems: Vec<String>) -> Self {
        let mut message = header.to_owned();
        for p in &problems {
            message.push_str("\n  - ");
            message.push_str(p);
        }
        Self { message, problems }
    }

    /// A single-message refusal, like the Go services' `fmt.Errorf("X is required")`.
    pub fn message(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            problems: vec![message.clone()],
            message,
        }
    }

    pub fn problems(&self) -> &[String] {
        &self.problems
    }
}
