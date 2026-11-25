# telemetry-svc requests to the lead

All source in this crate is uncompiled and untested. Nothing below was applied by the implementing agent.

## LOCK-EDITS

Dependency names added or removed in `telemetry-svc/Cargo.toml` by the 2026-11-23 (second) pass: **none added, none removed.**
The new modules (`trace.rs`, `ratelimit.rs`, `http_layer.rs`, `interval_wire.rs`) use only crates the manifest already
lists: `axum`, `bliss-auth`, `bliss-config` (now also `bliss_config::py::is_production` from `api.rs`), `bliss-error`,
`bliss-kafka` (`consumer::Header` in `trace.rs`), `bliss-redis`, `chrono`, `reqwest`, `serde_json`, `tokio`
(`task_local!`), `tracing-subscriber` (`EnvFilter`, already built with `env-filter`), `uuid` (v4 for random span ids).

Earlier passes (already recorded in the service report): `bliss-crypto` (feature `postgres`) added; `uuid` gained `v4`.
Please re-verify that `Cargo.lock` lists `telemetry-svc`'s dependency edges accordingly.

## SHARED-CRATE-REQUESTS

1. **A shared HTTP-envelope / rate-limit crate (D-06).** sticky-svc, integrations-svc and now telemetry-svc each carry a
   hand-copied fixed-window `INCR` limiter and a CORS / security-header / request-id / body-cap middleware set.
   telemetry-svc's `ratelimit.rs` (route table, per-route scope, user-else-IP key, `Decision` + task-local for headers) and
   `http_layer.rs` are the most complete copy (Starlette CORS preflight semantics, `Allow` on 405, canonical 429 rendered
   with the INBOUND request id as slowapi's handler does). Suggested home: a `bliss-http` crate. Do not extract until D-06
   is decided, because the bucket scheme is what would change.
2. **`bliss-error`: nothing required**, but note the 429 envelope's `requestId` is the inbound `X-Request-Id` (or `""`),
   not the resolved id, in the legacy slowapi handler; `http_layer.rs` renders it itself for that reason.
3. **Shared pydantic-shape validation.** `validate.rs` (telemetry) and task-svc's flatter module should become one crate;
   `interval_wire.rs` adds datetime (`datetime_parsing`, `timestamp_offset`), UUID, `Literal` and list-bound helpers worth
   promoting with it.
4. **`bliss-http-metrics`: nothing required.** `http_layer::wrap` is applied first and `instrument` LAST in `main.rs::app`.
5. **`bliss-kafka::consumer::Consumer`: nothing required.** `trace::from_kafka_headers` reads `ReceivedMessage.headers`.

## NEW-CRATES-NEEDED

* **OpenTelemetry spans** (only if the owner wants spans, not just `traceparent` propagation; production runs with
  `OTEL_EXPORTER_OTLP_ENDPOINT` unset per register item D-I8): `opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp`
  (gRPC, which pulls `tonic`/`prost`), and `tracing-opentelemetry` (or direct tracer use) for server, client, DB and Kafka
  CONSUMER spans; `opentelemetry-http` for header carriers. `trace.rs` implements everything that needs none of them
  (parse/validate/propagate `traceparent` + `tracestate`, child span ids, Kafka header extraction).
* `tower-http` (`CatchPanicLayer`) would turn a handler panic into the legacy `500 internal_error` envelope; not needed for
  parity of any tested path, sticky-svc has the same gap.
* chrono (D-C1) and a time-zone crate (D-T1) remain owner decisions, unchanged from the earlier report.

## QUESTIONS

1. **Desktop sampler and browser-extension ingest-token paths do not exist in the legacy tree.** See the service report,
   section "Desktop sampler / ingest tokens". `services/telemetry-svc/app/` has no `agent`, `otlp_bridge`, `otlp_logs` or
   `sessionizer` module and no route that reads or writes `ingest_tokens` (only the table DDL, its RLS policy and the org
   purge reference it). `infra/observability/otel-collector.yaml`, `tests/test_otlp_logs.py`, `tests/integration/test_sessionizer.py`,
   `migrations/0005` and `0007` refer to modules/routes (`routes/agent.py`, `routes/otlp_bridge.py`, `POST
   /telemetry/otlp/logs`, `X-Ingest-Token`) that are absent, and the tests guard with `importorskip`. Is the production
   telemetry-svc image built from this tree? If a different (richer) source exists, please point to it; if this tree is
   the truth, the collector's `otlphttp/activity` exporter currently receives 404 from telemetry-svc and the pairing
   tokens are an unused table. Rust follows the tree: unknown path -> 404 JSON, table untouched, purge/RLS check kept.
2. **slowapi semantics to confirm in the differential run** (library source is not in the repository): (a) a decorated
   route's limit REPLACES the 600/min default for that route; (b) the decorator check runs after 401/422; (c) default-limit
   buckets are per route and per key; (d) success responses carry `X-RateLimit-Limit|Remaining|Reset` and `Retry-After`
   (only the first three are reproduced; same decision as D-I2). If (a) is wrong, a Rust beacon call is limited too
   leniently (the 600 default would apply in addition).
3. **HEAD on GET routes.** axum answers `HEAD`; FastAPI answers 405. axum panics on overlapping method registrations, so
   this is left as a documented deviation. Confirm nothing depends on it.
4. **`/docs`, `/redoc`, `/openapi.json`** exist outside production in the legacy service and 404 here (same as sticky-svc).
5. **Legacy gap kept:** the org purge does not delete `meeting_stints`, `activity_devices`, `activity_ingest_counters`
   (all carry `org_id`); `org_purge.py::_TABLES` omits them and `purge.rs` copies the list. Say if the purge should be
   extended (a behaviour change, not a port).
