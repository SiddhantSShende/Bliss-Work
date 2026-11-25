# sticky-svc REQUESTS (for the lead)

Nothing below was compiled. Shared crates, `Cargo.toml` and `Cargo.lock` were not edited.

## LOCK-EDITS

Package `sticky-svc` (`rust-services/sticky-svc/Cargo.toml` already edited):

* added normal dependencies: `bliss-observability` (path crate), `getrandom` (`{ workspace = true }`, locked `0.3`), `http-body` (`"1"`, already in the lock graph via axum)
* added dev-dependency: `tower` (`0.5`, feature `util`, already locked; same as integrations-svc)
* removed: none (`tracing-subscriber`'s `env-filter` feature is no longer used by `main.rs`; the feature set is unchanged)

In `Cargo.lock`, the `sticky-svc` package `dependencies` list gains `bliss-observability`, `getrandom`, `http-body`, `tower`.

## SHARED-CRATE-REQUESTS

1. **`bliss-http-metrics`: `http_request_size_bytes` / `http_response_size_bytes`** (what the Python instrumentator `metrics.default()` registers). Note: `crates/bliss-http-metrics/src/size.rs` already exists in the working copy but `lib.rs` has no `mod size;` and no `render()` it refers to, so it is not wired. Exact spec:
   * Two prometheus `summary` series with a single label `handler` (matched route template, `none` when unmatched). Output is `_count` and `_sum` only (NO quantile lines), HELP strings exactly
     `Content length of incoming requests by handler. Only value of header is respected. Otherwise ignored. No percentile calculated. ` and the same with `outgoing responses` (trailing space included), `# TYPE ... summary`, samples rendered as floats (`12.0`). The `_created` series is not required (nothing in `infra/observability` reads it).
   * Observation on every request, after the response: request size = `int(Content-Length)` of the REQUEST header, 0 if absent; response size = `Content-Length` of the RESPONSE, and since axum/hyper add that header after middleware, fall back to `response.body().size_hint().exact()` (0 if unknown). Both summaries are observed for every request (absent = 0, not skipped).
   * The `metrics` exporter cannot render a count/sum-only summary: keep a registry in the crate and append `render_summaries()` to the exporter text in a `render(handle)` helper that services call from their `/metrics` handler.
   * Service-local implementation delivered as a stopgap: `sticky-svc/src/http_size.rs` (middleware `track`, `render_summaries`), wired in `main.rs` (layer after `instrument`) and `app.rs::metrics`. Delete both when the shared crate provides it.
2. **`bliss-observability`: a `tracing_subscriber::Layer` that renders structlog lines** (`bliss_observability::tracing_layer::init(level)`), moved from the service-local `sticky-svc/src/structlog_layer.rs` (identical copy in integrations-svc). It needs `tracing`/`tracing-subscriber` as dependencies of the crate. Both services use it for the legacy JSON log format.
3. **`bliss-kafka::producer`: selectable partitioner (important, affects every service whose legacy producer is Python).** `Producer` always assigns the kafka-go `Hash` (FNV-1a) partition (`partitioner.rs`). The Python legacy services (this one and integrations-svc outbox; also task-svc, auth-svc, telemetry-svc) use aiokafka's `DefaultPartitioner`: Java murmur2 (seed `0x9747b28c`), `(murmur2(key) & 0x7fffffff) % partition_count`. For UUID keys over 12 partitions the two agree for only about 8.6 % of keys (measured on 2,000 random UUIDs), so a mixed Python/Rust rollout, or a rollback, splits one key's events across two partitions and loses per-key ordering (`sticky.pin.changed` keyed by assignee, `integration.activity.created` keyed by recipient). Needed: `Producer::partitioner(Partitioner::{KafkaGoHash, Murmur2})` (default unchanged), murmur2 reference below. The integrations differential did not catch this: its two keys (`a0000000-...a1`, `...a2`) happen to land on the same partition under both functions with 3 partitions (checked).
   ```text
   murmur2(data): h = 0x9747b28c ^ len;  for each 4-byte LE block k: k*=m; k^=k>>24; k*=m; h*=m; h^=k   (m=0x5bd1e995, u32 wrapping)
   tail (len%4 bytes): 3 => h^=b[2]<<16; 2 => h^=b[1]<<8; 1 => h^=b[0]; h*=m      then  h^=h>>13; h*=m; h^=h>>15
   vectors (signed i32): "21" -> -973932308, "foobar" -> -790332482, "abc" -> 479470107,
     "a-little-bit-long-string" -> -985981536, "a-little-bit-longer-string" -> -1486304829
   partition vectors (aiokafka form, 3 / 12 partitions): "a0000000-0000-4000-8000-0000000000a1" -> 2 / 11; "...a2" -> 1 / 1
   ```
   (the five `-9...`/`479...` vectors are Kafka's own `UtilsTest`; I re-derived all of them in a pure-Python port while writing this.)
4. `bliss-config`/pydantic note (information): sticky-svc config now treats a set-but-empty variable as an empty string (pydantic-settings), like integrations-svc. No shared change needed.

## NEW-CRATES-NEEDED

For real OpenTelemetry (spans and OTLP export; legacy `app/tracing.py`): `opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp` (gRPC, `tonic`), `tracing-opentelemetry`, and `opentelemetry-semantic-conventions` if resource attributes are wanted. None is in `Cargo.lock`. Without them the service reproduces only the Kafka `traceparent` header (see `src/trace.rs`). A workspace decision (D-I8 equivalent).

## QUESTIONS

1. Tracing: keep "`traceparent` only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set" (legacy default, implemented) or port OTel workspace-wide?
2. D-06 (rate limiter): see `docs/migration/rust/sticky-svc-migration.md` section "D-06 compatibility notes" for what differs from slowapi.
3. `/docs/oauth2-redirect` (Swagger's static helper page, served by FastAPI outside production) is not reproduced; it needs the FastAPI template text from the real image if wanted.
4. The working copy's `services/sticky-svc/app/auth.py` lacks the UUID-claim validation described in `sticky-svc-migration.md` (the production checkout shows an uncommitted `auth.py` change); confirm which legacy version the Rust service must match for invalid UUID claims (Rust answers 401 `missing claims`).
