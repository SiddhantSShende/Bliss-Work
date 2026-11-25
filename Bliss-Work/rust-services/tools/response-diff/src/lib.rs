//! Compare a recorded HTTP exchange from the legacy service with the one from its
//! Rust replacement.
//!
//! The design rule is that **nothing is ignored silently**. Every relaxation of
//! "these must be byte-identical" is a [`rules`] entry that must carry a non-empty
//! `reason`, and every relaxation that actually fired is listed in the report's
//! `applied` section. A dynamic value (a generated token, a duration header) is
//! compared with an explicit pattern both sides must satisfy, never dropped.

pub mod compare;
pub mod model;
pub mod redact;
pub mod report;
pub mod rules;

pub use compare::compare;
pub use model::{Body, Exchange, Header, RecordedRequest, RecordedResponse};
pub use redact::Redactor;
pub use report::{AppliedRule, DiffReport, Mismatch, Verdict};
pub use rules::Rules;
