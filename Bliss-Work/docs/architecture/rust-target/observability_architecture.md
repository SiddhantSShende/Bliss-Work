# Observability and Operability Architecture

Section 18 of the design brief. Instrumentation conventions only — production infrastructure/deployment of the observability stack itself is out of scope per brief §3.4 (this document specifies application-level requirements; it does not investigate or design production monitoring deployment).

## 1. Current state — not assumed fully operational (AUDIT-VERIFIED, must be stated plainly)

The current system is instrumented in code (every service imports a `metrics`/`tracing`-equivalent module; `shared/tracing`, `shared/logging_setup` exist; ws-gateway alone has a 932-line `metrics.go`) but **the observability stack itself (`otel-collector`, `prometheus`, `pushgateway`, `postgres-exporter`, `redis-exporter`, `kafka-exporter`, `cadvisor`, `alertmanager`, `tempo`, `loki`, `grafana`) is defined in `docker-compose.prod.yml` with no Compose `profiles:` gate but was confirmed NOT running on the inspected host** (Phase 1 BW-06). Root cause (AUDIT-VERIFIED, Phase 2 §9 BW2-02): `Makefile:358-365`'s `DEPLOY_CORE_SERVICES` allowlist deliberately excludes these 11 containers from the automated `make prod-deploy` target; standing them up requires a separate, manual step that has never been run (or was run once and torn down) on the inspected host. Additionally, `pg_stat_statements` is not installed on the inspected Postgres instance (Phase 2 §4b) — per-query latency data is unavailable even read-only, independent of whether Prometheus/Grafana are ever turned back on.

**This is not a Rust-migration-caused gap and this migration does not fix it by itself** — a Rust rewrite does not plug in an unplugged Prometheus (AUDIT-VERIFIED conclusion, Phase 1 §20/§Final assessment). It is listed here because `performance_and_capacity_requirements.md`'s provisional targets cannot be validated without it, and because this migration's own Rust services should emit telemetry in a form this stack (once restored) can actually consume.

## 2. Target instrumentation conventions (DESIGN-DECISION, implemented via `bliss-observability`)

| Concern | Convention |
|---|---|
| Structured logging | `tracing` + `tracing-subscriber` JSON formatter; every log line includes `service`, `request_id`, `org_id` (where applicable), `trace_id`/`span_id` |
| Distributed tracing | `tracing-opentelemetry`, exporting OTLP to the same `otel-collector` target the existing compose file already defines — no new collector endpoint introduced |
| Metrics | `metrics` crate + Prometheus exporter, targeting the existing `pushgateway`/`prometheus` scrape convention |
| Correlation IDs | `X-Request-Id` propagated end-to-end, matching the existing cross-stack `authDiag`/`X-Request-Id` correlation convention already used to debug BW2-03 (AUDIT-VERIFIED, Phase 2 §6/§7) — a Rust service must accept and propagate an inbound `X-Request-Id`, generating one only if absent, exactly as the current convention implies |
| Error classification | Every `AppError` variant (`error_handling_and_reliability.md`) is tagged for metrics purposes (error category, retryable y/n) so dashboards can distinguish client errors from genuine incidents |
| Audit events | `bliss-audit`'s `write_audit` calls are themselves traced (span per audit write) so a slow or failing audit write is independently visible, not hidden inside whatever request triggered it |

## 3. Required per-service metrics (minimum set, DESIGN-DECISION)

- Request latency (p50/p95/p99), by route.
- Database query latency, by query/operation name (directly answers the `pg_stat_statements`-shaped gap at the application layer, independent of whether that extension is ever enabled).
- Kafka consumer lag, by topic/partition, per consumer group — directly relevant given the one real anomaly any phase found (`routing.events.v1`'s self-consumption lag, fully root-caused as a correctly-logged non-issue, Phase 3 §7) was only visible because someone looked at consumer-group state manually; this should be a first-class metric, not something found by manual inspection.
- Redis latency and connection-pool saturation.
- WebSocket connection counts, live per-pod (ws-gateway) — directly needed to validate `performance_and_capacity_requirements.md`'s connection-scaling targets.
- Backpressure/shed events — a counter for every time ws-gateway's 64-slot buffer sheds a connection, so the 512→64 incident class is visible in metrics the moment it starts recurring, not discovered again by a production OOM.
- Queue depth — outbox table backlog (`bliss-outbox`'s own unpublished-row count), per service.
- Worker failures and retry counts — per background job (§`outbox_and_background_jobs.md`).
- Authentication failures (by reason: expired, bad signature, unknown kid, missing claim) and authorization failures (stale authz-version, insufficient role) — separately counted, since conflating them would hide exactly the kind of JWKS-fetch-flood/kid-miss-flood scenario `authentication_and_authorization_architecture.md` §1 is designed to defend against.

## 4. What this document does not do

It does not investigate production infrastructure, DNS, TLS, or deployment topology (explicitly out of scope, brief §3.4). It does not design a new production monitoring deployment — the existing `docker-compose.prod.yml` definitions for the observability stack are assumed adequate once actually deployed; this document specifies what Rust services must emit into that stack, not how the stack itself gets turned on (that is the deploy-tooling fix named in Phase 2 §9, independent of this migration).
