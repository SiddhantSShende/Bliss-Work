# OpenTelemetry gap assessment (2026-11-25)

Written for: the migration owner deciding Q-OTEL, and the engineer who would implement it.

## Status (the only accurate classification)

**TRACE CONTEXT PROPAGATION IMPLEMENTED — OPENTELEMETRY EXPORT NOT IMPLEMENTED**

`Cargo.lock` contains **0** `opentelemetry*` / `tracing-opentelemetry` packages (checked: `grep -c opentelemetry Cargo.lock` = 0). No Rust service
creates a span, runs an SDK, or exports anything over OTLP. What exists is W3C `traceparent` header logic in three services plus one Kafka-header
accessor. This must not be described as "OpenTelemetry integration" in any status document.

## What exists

| Capability | Where | Real behaviour | Gate |
|---|---|---|---|
| Parse / validate inbound `traceparent` (+ `tracestate`) | `telemetry-svc/src/trace.rs`, `sticky-svc/src/trace.rs`, `integrations-svc/src/trace.rs` | syntactic W3C check (version, 32-hex trace id, 16-hex span id, neither all-zero, flags) | pure functions |
| HTTP server-side context | `telemetry-svc` (`http_layer.rs`, task-local `TraceContext`) | continues the inbound trace id with a fresh span id, or starts a fresh root when the header is absent/invalid | only after `trace::enable(endpoint)` |
| HTTP client propagation | `telemetry-svc` outbound calls (task-svc, auth-svc, messaging-svc) | stamps a child `traceparent` (+ `tracestate` if the parent carried a valid one) | same gate |
| Kafka producer propagation | `sticky-svc`, `integrations-svc` outbox publishers (`workers.rs`) | one NEW trace per outbox row; header `traceparent` only (never `tracestate`, no baggage), valid `00-<32 hex>-<16 hex>-01` (an earlier invalid `u128` span id was replaced) | `OTEL_EXPORTER_OTLP_ENDPOINT` set and non-empty |
| Kafka consumer extraction | `crates/bliss-kafka/src/consumer.rs` `w3c_traceparent()` accessor; used by telemetry's consumer | returns the raw header bytes | n/a |
| Unit tests | 6 (telemetry) + 4 (sticky) + 4 (integrations) in the three `trace.rs` files | header grammar and child-context rules | run in the workspace gate |

All of it is gated on `OTEL_EXPORTER_OTLP_ENDPOINT`, exactly as the legacy services gate `setup_tracing`.

## What is missing

| Item | State |
|---|---|
| Spans (SERVER per request, CLIENT per outbound call, CONSUMER/PRODUCER per message, DB spans) | **none created anywhere** |
| Span lifecycle (start/end, status, error recording, attributes) | none |
| OpenTelemetry SDK, OTLP exporter (gRPC 4317), batch processor, resource attributes (`service.name`, version), sampler | not present (0 crates) |
| `tracing` -> OpenTelemetry bridge | not present |
| Trace/log correlation (trace id on JSON log lines) | none: `bliss-observability` emits no trace/span id fields |
| Exporter shutdown/flush on SIGTERM | n/a (no exporter) |
| Sensitive-attribute filtering policy for span attributes (emails, tokens) | n/a, but must be designed with the exporter (see DLQ privacy work) |
| Propagation in the other services | `ws-gateway`, `task-svc`, `notification-svc`, `messaging-svc`, `email-worker`: source comments say "Not ported: OpenTelemetry spans"; `auth-svc`, `billing-svc`: nothing |
| Metrics | Prometheus-format `/metrics` per service (not OTel); no change needed for parity |

Stale headers: the three `trace.rs` files still say "written without a compiler; never compiled or executed". They are compiled and unit-tested
as of 2026-11-25 (not validated against a real collector).

## Is real OpenTelemetry required by the migration specification?

* The **legacy contract**: 11 legacy services wire OpenTelemetry (`setup_tracing`, FastAPI/httpx/SQLAlchemy/Kafka instrumentation, OTLP/gRPC export). It is a
  **no-op unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set**.
* The migration documents carry it as an **open owner decision, Q-OTEL** ("approve the OpenTelemetry crate set workspace-wide"), and
  `REMAINING_WORK_BEFORE_SUCCESS` item 17 lists it as required before "OpenTelemetry coverage" may be claimed. Nothing approves the crates yet.
* **Owner decision D-I8 says production runs with the endpoint UNSET**, so legacy production emits nothing.

### Finding that needs the owner's eyes (RESOLVED later the same day: `.env.prod` count = 0, endpoint NOT set; see `MICROSERVICE_BUILD_CERTIFICATION.md` section 8. Original text kept below)

The shipped production wiring points the other way:

* `docker-compose.prod.yml` runs an `otel-collector` service (`otel/opentelemetry-collector-contrib:0.115.1`) with **no `profiles:` gate**;
* every service inherits `env_file: .env.prod` (`<<: *svc-defaults`);
* `.env.example` line 214 ships `OTEL_EXPORTER_OTLP_ENDPOINT=http://otel-collector:4317` as the default.

If `.env.prod` was created from that example, **production legacy services are exporting traces today, and D-I8's premise is wrong**. Cutting a service over
to its Rust replacement would then silently drop that service from distributed traces. I did not read `.env.prod` (it holds secrets). The owner can settle it
without exposing any value: `grep -c '^OTEL_EXPORTER_OTLP_ENDPOINT=.' .env.prod` (1 = set, 0 = unset).

### Conclusion

* If the endpoint is **unset** in production: real OTel is NOT required for production parity; it is required only to honour the legacy behaviour when someone
  sets the variable, and can be scheduled after cutover with a recorded deferral.
* If it is **set**: real OTel is a **cutover blocker for every service** that is to be replaced (observability regression otherwise).
* Either way it must stay `OPENTELEMETRY EXPORT NOT IMPLEMENTED` in every status document until the proposal is built and validated.

An implementation proposal is in `OPENTELEMETRY_IMPLEMENTATION_PROPOSAL.md`. Nothing in it was built, and no observability infrastructure was touched.
