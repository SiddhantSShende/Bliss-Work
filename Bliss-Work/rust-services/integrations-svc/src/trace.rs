//! W3C trace-context (`traceparent`) logic that needs no OpenTelemetry crate.
//!
//! Legacy (`services/shared/tracing/tracing.py`, `app/outbox.py`): `OTEL_EXPORTER_OTLP_ENDPOINT` unset or empty =>
//! tracing is off and the outbox publisher sends NO Kafka headers. Set => the drain loop opens a PRODUCER span
//! per row (no parent: the poller is a background task, so each row starts a NEW trace, sampled) and
//! `inject_headers()` stamps `traceparent` (never `tracestate`, no baggage) on the record.
//! The legacy CONSUMER never extracts a context, and sticky-svc makes no outbound HTTP calls, so the Kafka
//! `traceparent` of an outbox row is the only place a trace id leaves the service.
//!
//! This module reproduces exactly that wire behaviour: [`enabled`] reads the same variable, [`new_traceparent`]
//! mints a fresh valid header (`00-<32 hex>-<16 hex>-01`, neither id all zero). It cannot export spans: that needs
//! the OpenTelemetry crates (see `docs/migration/rust/integrations-svc-migration.md (section "Merged record: integrations-svc REQUESTS (for the lead)")` NEW-CRATES-NEEDED), so with tracing on a header refers to a trace that
//! is never exported. [`parse`] / [`child_of`] implement the validation and propagation rules for the day an HTTP
//! or consumer hop is wired.
//!
//! The previous implementation emitted an unconditional header whose span id was a `u128` formatted `{:016x}`
//! (up to 32 hex digits: not a valid `traceparent`); that is replaced.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_config::Env;

/// `OTEL_EXPORTER_OTLP_ENDPOINT` set and non-empty (`if not endpoint: return`).
pub fn enabled(env: &Env) -> bool {
    env.get("OTEL_EXPORTER_OTLP_ENDPOINT")
        .is_some_and(|value| !value.is_empty())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceContext {
    pub trace_id: [u8; 16],
    pub span_id: [u8; 8],
    pub flags: u8,
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

impl TraceContext {
    /// `00-<trace id>-<span id>-<flags>`.
    pub fn header(&self) -> String {
        format!(
            "00-{}-{}-{:02x}",
            hex(&self.trace_id),
            hex(&self.span_id),
            self.flags
        )
    }
}

fn random_nonzero<const N: usize>() -> Option<[u8; N]> {
    for _ in 0..4 {
        let mut buffer = [0u8; N];
        getrandom::fill(&mut buffer).ok()?;
        if buffer.iter().any(|byte| *byte != 0) {
            return Some(buffer);
        }
    }
    None
}

/// A fresh root context, sampled (`01`), as the SDK's default `ParentBased(ALWAYS_ON)` sampler produces.
pub fn new_root() -> Option<TraceContext> {
    Some(TraceContext {
        trace_id: random_nonzero::<16>()?,
        span_id: random_nonzero::<8>()?,
        flags: 1,
    })
}

/// A fresh `traceparent` header value, or `None` if the OS RNG failed (the publish then goes without a header).
pub fn new_traceparent() -> Option<String> {
    new_root().map(|context| context.header())
}

fn hex_decode<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut out = [0u8; N];
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// W3C Trace Context level 1 parsing: version `00` has exactly four fields; a higher version (not `ff`) may carry
/// more but its first four must parse; lower-case hex only; all-zero ids and version `ff` are invalid.
pub fn parse(value: &str) -> Option<TraceContext> {
    let mut parts = value.trim().split('-');
    let (version, trace, span, flags) =
        (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let extra = parts.next();
    let version = hex_decode::<1>(version)?[0];
    if version == 0xff || (version == 0 && extra.is_some()) {
        return None;
    }
    let trace_id = hex_decode::<16>(trace)?;
    let span_id = hex_decode::<8>(span)?;
    let flags = hex_decode::<1>(flags)?[0];
    if trace_id.iter().all(|b| *b == 0) || span_id.iter().all(|b| *b == 0) {
        return None;
    }
    Some(TraceContext {
        trace_id,
        span_id,
        flags,
    })
}

/// A child span of `parent`: same trace id and flags, new span id.
pub fn child_of(parent: &TraceContext) -> Option<TraceContext> {
    Some(TraceContext {
        trace_id: parent.trace_id,
        span_id: random_nonzero::<8>()?,
        flags: parent.flags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_only_for_a_non_empty_endpoint() {
        assert!(!enabled(&Env::from_pairs([("X", "y")])));
        assert!(!enabled(&Env::from_pairs([(
            "OTEL_EXPORTER_OTLP_ENDPOINT",
            ""
        )])));
        assert!(enabled(&Env::from_pairs([(
            "OTEL_EXPORTER_OTLP_ENDPOINT",
            "http://otel:4317"
        )])));
    }

    #[test]
    fn a_minted_header_is_valid_and_fresh() {
        let a = new_traceparent().unwrap();
        let b = new_traceparent().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.len(), 55);
        let parsed = parse(&a).expect("round trip");
        assert_eq!(parsed.flags, 1);
        assert_eq!(parsed.header(), a);
    }

    #[test]
    fn parsing_rejects_what_the_spec_rejects() {
        let good = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        assert!(parse(good).is_some());
        for bad in [
            "",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7",
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
            "ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-extra",
            "00-4bf92f3577b34da6a3ce929d0e0e473-00f067aa0ba902b7-01",
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        assert!(parse("01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-extra").is_some());
    }

    #[test]
    fn a_child_keeps_the_trace_and_changes_the_span() {
        let parent = parse("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01").unwrap();
        let child = child_of(&parent).unwrap();
        assert_eq!(child.trace_id, parent.trace_id);
        assert_ne!(child.span_id, parent.span_id);
    }
}
