# OpenTelemetry implementation proposal (NOT approved, NOT built)

Written for: the owner (decision Q-OTEL) and the engineer who would implement it. Depends on the finding in `OPENTELEMETRY_GAP_ASSESSMENT.md` about whether
production sets `OTEL_EXPORTER_OTLP_ENDPOINT`.

## Decision requested

Approve a single OpenTelemetry crate set for the whole workspace (Q-OTEL). Until then no Rust service may claim OpenTelemetry coverage.

## Scope (parity with the legacy behaviour, nothing more)

Everything is **inert unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set and non-empty** (legacy gate). When set:

1. A shared crate `bliss-otel` (new) owning: resource (`service.name`, `service.version`), OTLP/gRPC exporter with a batch processor and bounded queue, ParentBased
   sampler (default always-on to match legacy), W3C TraceContext propagator, `init(service_name) -> Guard`, and **flush-on-drop**.
2. `tracing` -> OpenTelemetry bridge so existing `tracing` spans become OTel spans; one init call in each `main`.
3. HTTP: an axum/tower layer creating a SERVER span per request (continuing an inbound `traceparent`) and a reqwest wrapper creating a CLIENT span + injecting `traceparent`
   (replaces the hand-rolled header code in the three `trace.rs` files, whose unit tests become the migration regression suite).
4. Kafka: PRODUCER span + header injection in `bliss-kafka` producer; CONSUMER span + extraction in `bliss-kafka` consumer (the `w3c_traceparent()` accessor is the seed).
5. DB: optional spans around `bliss-db` transactions (legacy had SQLAlchemy/asyncpg spans) with **no SQL text or parameters** as attributes.
6. Log correlation (new, not in legacy): add `trace_id`/`span_id` to the JSON log line when a span is active.

## Crates (to be pinned with `--locked` and reviewed at approval time)

`opentelemetry`, `opentelemetry_sdk` (rt-tokio), `opentelemetry-otlp` (grpc-tonic) and `tracing-opentelemetry`, versions mutually compatible and buildable on
the pinned 1.100.0 toolchain. Expect `tonic`/`prost` (and their dependency trees) to enter the lock: this is the main supply-chain cost, so `cargo deny` and
`cargo audit` must be re-run in the same change and the licence allow-list reviewed (see `DEPENDENCY_AUDIT.md`).

## Privacy and security requirements (non-negotiable)

* Span attributes are an allow-list: ids, status codes, route templates, topic/partition/offset. **Never** emails, tokens, request bodies, SQL, SMTP replies,
  `Authorization`/cookie headers, or secret URLs (same principle as the DLQ privacy fix). A unit test asserts redaction on every span builder.
* Exporter failure must never fail a request or block shutdown (bounded queue, drop on overflow, 5 s flush timeout).
* No new listening port; export is outbound-only to the configured endpoint.

## Phasing

| Phase | Content | Exit evidence |
|---|---|---|
| 0 | owner decides Q-OTEL and the production-endpoint question | signed decision |
| 1 | `bliss-otel` + `bliss-kafka` producer/consumer + one pilot service (telemetry-svc) | unit tests + a local `otel-collector` (logging exporter) integration test on an isolated host |
| 2 | HTTP layers + remaining Kafka services (sticky-svc, integrations-svc, task-svc, notification-svc, ws-gateway, email-worker) | per-service trace continuity test across HTTP -> Kafka -> consumer |
| 3 | auth-svc, billing-svc, messaging-svc | same |
| 4 | differential: legacy vs Rust trace shapes (span names/kinds/attributes) against the same collector | diff report, accepted differences written down |

## Acceptance criteria

* Zero spans and zero network I/O when the endpoint is unset (test).
* With the endpoint set: one SERVER span per HTTP request continuing an inbound `traceparent`; PRODUCER/CONSUMER spans linked across Kafka; spans carry `service.name`.
* No sensitive value in any exported attribute (test with a canary email/token).
* Graceful shutdown flushes pending spans within 5 s; exporter outage does not change request latency beyond noise (load test).
* `cargo deny`/`cargo audit` clean or documented; `Cargo.lock` delta limited to the approved crates.

## Not proposed here

A metrics-over-OTLP pipeline (the Rust services keep Prometheus `/metrics`, matching legacy), logs-over-OTLP, and any change to the production collector or compose file.
