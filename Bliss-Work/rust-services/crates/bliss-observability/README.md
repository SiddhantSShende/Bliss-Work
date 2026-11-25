# bliss-observability

Logs and metrics in the formats the legacy services print, because log pipelines, dashboards and alert rules were written against those formats.

```rust
use bliss_observability::log::{Logger, Level};
use serde_json::json;

let log = Logger::slog(0);                       // Go services: INFO and above
log.info("sweep_done", &[("claimed", json!(3)), ("dry_run", json!(false))]);
// {"time":"2026-11-17T10:00:00.123456789Z","level":"INFO","msg":"sweep_done","claimed":3,"dry_run":false}

let log = Logger::structlog(20);                 // Python services: INFO and above
log.info("pin_created", &[("pin_id", json!("p1"))]);
// {"pin_id": "p1", "event": "pin_created", "request_id": "ab12…", "level": "info", "timestamp": "2026-11-17T10:00:00.123456Z"}
```

| | slog dialect (Go) | structlog dialect (Python) |
|---|---|---|
| Layout | `time`, `level` (UPPER), `msg`, then attributes in order | attributes, `event`, context (`request_id`), `level` (lower), `timestamp` |
| Separators | `,` `:` | `, ` `: ` |
| Non-ASCII | raw UTF-8 (U+2028/2029 and controls escaped) | `\uXXXX` everywhere outside printable ASCII (`ensure_ascii`), surrogate pairs |
| Time | RFC 3339 with trimmed nanoseconds, `Z` | `isoformat()` with microseconds (none when zero), `Z` |
| Levels | `DEBUG INFO WARN ERROR`; `Critical` prints `ERROR+4` | `debug info warning error critical` |
| Numbers | Go `encoding/json` floats | Python `repr(float)` |
| Request id | not applicable | read from the task's `bliss_error::request_id` scope, added unless a field already has that name |

A field named `level`/`timestamp` in the Python dialect keeps its position but takes the real value (a Python dict assignment). `event` as a field name is a `TypeError` in Python; here the message wins.

## Verified byte for byte against the real thing

`tests/gen_log_goldens.sh` runs, network-less and resource-capped:

* **the real Go 1.26 `log/slog` JSONHandler** (`golang:1.26`) over 35 cases;
* **the real structlog 24.4.0 pipeline** of the Python services (`shared_logging_setup.configure_logging`, run in the legacy `sticky-svc` image; only the clock is replaced) over the same cases: control characters, DEL, U+2028, astral characters, 64-bit integers, float edge cases, nested values, key collisions, nanosecond boundaries, request-id context;
* **17,114 doubles** through Python `json.dumps` and Go `json.Marshal` (edges, every decade ±1 ulp, human decimals, random bit patterns);
* **26 level names** through `getattr(logging, name.upper(), logging.INFO)`.

The bulk float corpus found a real bug that hand-picked cases missed: Rust's own float formatting rounds an exact shortest-digit tie up (`1500000000000000.25` → `…0.3`) where Python and Go round to even (`…0.2`). Digits now come from `ryu`, which agrees with both on all 17,114.

Mutation checks (no U+2028 escape, raw non-ASCII in the Python dialect, a float notation threshold off by one, an always-printed fraction, `event` moved first) each fail the suite.

## Metrics

`metrics::{Counter, Gauge, Exposition}`: Prometheus text exposition 0.0.4 (`# HELP`, `# TYPE`, sample), the layout of the Go services' hand-rolled renderer. `CONTENT_TYPE` is `text/plain; version=0.0.4`. Labelled series and histograms arrive with sticky-svc (`http_request_duration_seconds`, `db_pool_*`), against a real exposition to compare.

## Deliberate differences

1. Go prints the **local** time zone offset; a container without `TZ` is UTC, and this crate always writes UTC `Z`.
2. Non-finite floats cannot be a `serde_json::Value`; they are not representable here (Go writes an error marker, Python `NaN`/`Infinity`).
3. A Python level name that is a non-integer attribute of `logging` (`BASIC_FORMAT`) crashes Python at startup; here it falls back to INFO.
4. No tracebacks (`exc_info`/`exception` key): log the error as a field.
5. **OpenTelemetry tracing is not implemented.** The legacy sticky-relay has none; sticky-svc's `tracing.py` is ported with sticky-svc, when there is an OTLP endpoint to verify against.
