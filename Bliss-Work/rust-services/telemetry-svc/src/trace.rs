//! W3C trace-context (`traceparent` / `tracestate`) handling, the part of the legacy OpenTelemetry wiring
//! (`app/tracing.py`, `services/shared/tracing/tracing.py`) that needs no OpenTelemetry crate.
//!
//! WHAT THE LEGACY SERVICE DOES. `setup_tracing` is a NO-OP unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set and
//! non-empty (owner-decision register D-I8 records that production runs with it unset, so in production the
//! legacy service neither emits nor forwards a `traceparent`). When it IS set: the W3C tracecontext propagator is
//! installed, FastAPI is instrumented (one SERVER span per request, continuing an inbound `traceparent`), httpx
//! is instrumented (outbound calls to task-svc, auth-svc and messaging-svc carry a `traceparent` for a new CLIENT
//! span), SQLAlchemy/asyncpg get DB spans, and the Kafka consumer opens a CONSUMER span per message continuing the
//! producer's `traceparent`. Spans are exported over OTLP/gRPC. The service produces no Kafka messages.
//!
//! WHAT THIS MODULE DOES. Only the header logic: parse and validate an inbound `traceparent`, mint the server-span
//! context for the request (same trace id, fresh span id; a fresh root when the header is absent or invalid), keep it
//! in a task-local for the request, and stamp a child `traceparent` (+ `tracestate` when the parent carried a valid
//! one) on every outbound HTTP call. Spans are NOT created or exported: that needs the OpenTelemetry SDK and an OTLP
//! exporter, none of which is in `Cargo.lock` (see `docs/migration/rust/telemetry-svc-migration.md (section "Merged record: telemetry-svc requests to the lead")` NEW-CRATES-NEEDED). Everything here is inert unless
//! [`enable`] is called, which `main` does only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set, exactly the legacy gate.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};

use bliss_kafka::consumer::Header;

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Turn propagation on (the legacy `setup_tracing` gate: the endpoint variable is set and non-empty).
pub fn enable(endpoint: &str) {
    ENABLED.store(!endpoint.is_empty(), Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceContext {
    pub trace_id: [u8; 16],
    pub span_id: [u8; 8],
    pub flags: u8,
    pub tracestate: Option<String>,
}

tokio::task_local! {
    static CURRENT: Option<TraceContext>;
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2
        || !text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let mut out = [0u8; N];
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn random_bytes<const N: usize>() -> [u8; N] {
    // Two v4 UUIDs give 32 random bytes; an all-zero id is invalid in W3C, so retry on the (2^-64) zero case.
    loop {
        let mut out = [0u8; N];
        let source = [
            uuid::Uuid::new_v4().into_bytes(),
            uuid::Uuid::new_v4().into_bytes(),
        ]
        .concat();
        out.copy_from_slice(&source[..N]);
        if out.iter().any(|byte| *byte != 0) {
            return out;
        }
    }
}

/// `TraceContextTextMapPropagator.extract` for `traceparent`: lowercase hex only, four fields (version `00`
/// allows no more), version `ff` invalid, all-zero trace or span id invalid; other versions may append `-...`.
pub fn parse_traceparent(value: &str) -> Option<TraceContext> {
    let mut parts = value.split('-');
    let version = parts.next()?;
    let trace = parts.next()?;
    let span = parts.next()?;
    let flags = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    if version.len() != 2
        || !version
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        || version == "ff"
    {
        return None;
    }
    if version == "00" && !rest.is_empty() {
        return None;
    }
    let trace_id: [u8; 16] = unhex(trace)?;
    let span_id: [u8; 8] = unhex(span)?;
    let flags: [u8; 1] = unhex(flags)?;
    if trace_id.iter().all(|byte| *byte == 0) || span_id.iter().all(|byte| *byte == 0) {
        return None;
    }
    Some(TraceContext {
        trace_id,
        span_id,
        flags: flags[0],
        tracestate: None,
    })
}

/// A `tracestate` list is kept only when it is plausible (at most 32 `key=value` members, 512 bytes); the
/// propagator drops an invalid one rather than rejecting the request.
pub fn valid_tracestate(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 512 {
        return None;
    }
    let members: Vec<&str> = value
        .split(',')
        .map(str::trim)
        .filter(|member| !member.is_empty())
        .collect();
    if members.is_empty()
        || members.len() > 32
        || members.iter().any(|member| !member.contains('='))
    {
        return None;
    }
    Some(members.join(","))
}

impl TraceContext {
    /// A new sampled root (the SDK default sampler is parent-based always-on).
    pub fn new_root() -> Self {
        Self {
            trace_id: random_bytes(),
            span_id: random_bytes(),
            flags: 1,
            tracestate: None,
        }
    }

    /// The `traceparent` header value (`00-<trace>-<span>-<flags>`).
    pub fn traceparent(&self) -> String {
        format!(
            "00-{}-{}-{:02x}",
            hex(&self.trace_id),
            hex(&self.span_id),
            self.flags
        )
    }

    /// A child span: same trace, flags and tracestate, a fresh span id.
    pub fn child(&self) -> Self {
        Self {
            span_id: random_bytes(),
            ..self.clone()
        }
    }

    /// The context of the SERVER span for a request carrying these headers.
    pub fn from_request(traceparent: Option<&str>, tracestate: Option<&str>) -> Self {
        match traceparent.and_then(parse_traceparent) {
            Some(mut parent) => {
                parent.tracestate = tracestate.and_then(valid_tracestate);
                parent.child()
            }
            None => Self::new_root(),
        }
    }
}

/// The context a Kafka message continues (`extract_context(msg.headers)`): its `traceparent` header, with
/// `tracestate` when present and valid. The consumer span itself is not created (no OpenTelemetry crate).
pub fn from_kafka_headers(headers: &[Header]) -> Option<TraceContext> {
    let value = |name: &str| {
        headers
            .iter()
            .find(|header| header.key.eq_ignore_ascii_case(name))
            .and_then(|header| header.value.as_deref())
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
    };
    let mut context = parse_traceparent(value("traceparent")?)?;
    context.tracestate = value("tracestate").and_then(valid_tracestate);
    Some(context)
}

/// Run `future` with the request's server-span context as the current one. A plain pass-through when disabled.
pub async fn scope_request<F: Future>(
    traceparent: Option<&str>,
    tracestate: Option<&str>,
    future: F,
) -> F::Output {
    if !enabled() {
        return future.await;
    }
    CURRENT
        .scope(
            Some(TraceContext::from_request(traceparent, tracestate)),
            future,
        )
        .await
}

/// Headers to stamp on an outbound HTTP call when tracing is on: a CLIENT span under the current server span, or a NEW
/// ROOT outside a request scope (the httpx instrumentor starts a root span for the background roller's calls to
/// messaging-svc). Empty when disabled, as in the legacy service without an endpoint.
pub fn outbound_headers() -> Vec<(&'static str, String)> {
    if !enabled() {
        return Vec::new();
    }
    let client = match CURRENT.try_with(Clone::clone) {
        Ok(Some(current)) => current.child(),
        _ => TraceContext::new_root(),
    };
    let mut headers = vec![("traceparent", client.traceparent())];
    if let Some(state) = &client.tracestate {
        headers.push(("tracestate", state.clone()));
    }
    headers
}

/// Add [`outbound_headers`] to a `reqwest` request.
pub fn apply(mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    for (name, value) in outbound_headers() {
        request = request.header(name, value);
    }
    request
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const GOOD: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

    #[test]
    fn a_valid_traceparent_round_trips() {
        let parsed = parse_traceparent(GOOD).unwrap();
        assert_eq!(parsed.traceparent(), GOOD);
        assert_eq!(parsed.flags, 1);
    }

    #[test]
    fn invalid_traceparents_are_rejected() {
        for bad in [
            "",
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331",
            "ff-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
            "00-00000000000000000000000000000000-b7ad6b7169203331-01",
            "00-0af7651916cd43dd8448eb211c80319c-0000000000000000-01",
            "00-0AF7651916CD43DD8448EB211C80319C-b7ad6b7169203331-01",
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01-extra",
            "00-0af7651916cd43dd8448eb211c80319-b7ad6b7169203331-01",
        ] {
            assert!(parse_traceparent(bad).is_none(), "{bad}");
        }
        // A future version may append fields.
        assert!(
            parse_traceparent("01-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01-more")
                .is_some()
        );
    }

    #[test]
    fn a_request_continues_the_trace_with_a_fresh_span() {
        let context = TraceContext::from_request(Some(GOOD), Some("vendor=a, other=b"));
        let parent = parse_traceparent(GOOD).unwrap();
        assert_eq!(context.trace_id, parent.trace_id);
        assert_ne!(context.span_id, parent.span_id);
        assert_eq!(context.flags, 1);
        assert_eq!(context.tracestate.as_deref(), Some("vendor=a,other=b"));
        let unsampled = TraceContext::from_request(
            Some("00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-00"),
            None,
        );
        assert_eq!(unsampled.flags, 0, "the parent's sampling decision is kept");
    }

    #[test]
    fn a_missing_or_invalid_header_starts_a_new_sampled_root() {
        for header in [None, Some("garbage")] {
            let context = TraceContext::from_request(header, Some("a=b"));
            assert_eq!(context.flags, 1);
            assert!(
                context.tracestate.is_none(),
                "tracestate belongs to a valid parent only"
            );
            assert!(parse_traceparent(&context.traceparent()).is_some());
        }
    }

    #[test]
    fn tracestate_must_be_plausible() {
        assert_eq!(valid_tracestate("a=b,c=d").as_deref(), Some("a=b,c=d"));
        assert!(valid_tracestate("nonsense").is_none());
        assert!(valid_tracestate(&"a=b,".repeat(40)).is_none());
        assert!(valid_tracestate("").is_none());
    }

    #[test]
    fn kafka_headers_are_read_case_insensitively() {
        let headers = vec![
            Header {
                key: "Traceparent".to_owned(),
                value: Some(GOOD.as_bytes().to_vec()),
            },
            Header {
                key: "tracestate".to_owned(),
                value: Some(b"a=b".to_vec()),
            },
        ];
        let context = from_kafka_headers(&headers).unwrap();
        assert_eq!(context.tracestate.as_deref(), Some("a=b"));
        assert!(from_kafka_headers(&[]).is_none());
    }

    #[tokio::test]
    async fn propagation_is_inert_until_enabled_and_roots_outside_a_scope() {
        enable("");
        assert!(outbound_headers().is_empty());
        let inside = scope_request(Some(GOOD), None, async { outbound_headers() }).await;
        assert!(
            inside.is_empty(),
            "disabled means no header, as in the legacy service without an endpoint"
        );
        enable("http://otel-collector:4317");
        let root = outbound_headers();
        assert_eq!(
            root.len(),
            1,
            "outside a request (the roller) a new root span is started"
        );
        assert!(parse_traceparent(&root[0].1).is_some());
        let inside = scope_request(Some(GOOD), None, async { outbound_headers() }).await;
        assert_eq!(inside.len(), 1);
        let child = parse_traceparent(&inside[0].1).unwrap();
        assert_eq!(child.trace_id, parse_traceparent(GOOD).unwrap().trace_id);
        enable("");
    }
}
