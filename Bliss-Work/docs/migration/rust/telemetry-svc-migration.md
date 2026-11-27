# telemetry-svc Python-to-Rust migration

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `rust-services/telemetry-svc/REQUESTS.md` | [telemetry-svc requests to the lead](#merged-record-telemetry-svc-requests-to-the-lead) | `c5d2e0e904c7606a` |


Status: **IMPLEMENTATION_IN_PROGRESS, source-only.** Everything under `rust-services/telemetry-svc/` except the first
interval-ingest slice (see "History") is written without a compiler and has never been compiled, tested or run. No
parity, performance or production-readiness claim is made. Legacy Python and its deployment stay the rollback path.
Requests to the lead: `rust-services/telemetry-svc/REQUESTS.md`.

## 1. Legacy inventory (re-audited 2026-11-23 against the whole legacy tree)

Legacy `services/telemetry-svc/app/` (FastAPI, SQLAlchemy/asyncpg, aiokafka, slowapi). Every route, consumer, worker, job,
token path and table, and where it lands in Rust.

### HTTP routes (`main.py`, `routes/*.py`)

| Legacy | Rust | Status |
|---|---|---|
| `GET /healthz` `{"status":"ok","version":IMAGE_TAG}` | `main.rs::health` | written |
| `GET /readyz` (3 s `SELECT 1`, failure = 503 `{"error":{"code":"service_unavailable","message":"database unavailable",...}}`) | `main.rs::ready` (now returns the envelope; was a bare status) | written |
| `GET /metrics` (Instrumentator) | `main.rs::metrics` + `bliss_http_metrics` | written; `http_request_size/response_size_bytes` not ported |
| `POST /telemetry/beacon` (`routes/ingest.py`) | `beacon.rs`, `sessions.rs`, `activity.rs`, `audit.rs`, `session_device.rs`, `validate.rs` | written; 120/min budget now enforced |
| `POST /telemetry/intervals` (`routes/intervals.py`, `intervals.py`, `task_check.py`) | `api.rs::post_intervals`, `interval_wire.rs` (new), `intervals.rs` | written; pydantic-shape 422 and 60/min budget added this pass |
| `GET /telemetry/settings`, `PUT /telemetry/settings` (audited via auth-svc) | `api.rs::read_settings`, `settings.rs` | written |
| `GET /telemetry/members`, `.../{id}/timeline`, `.../{id}/sessions` (`routes/timeline.py`, `cursor.py`, `subject.py`) | `timeline.rs` | written |
| `GET /telemetry/members/{id}/summary`, `GET /telemetry/org/summary`, `GET /telemetry/export` | `analytics.rs` | written; export 10/min budget now enforced |
| Unknown path / wrong method (FastAPI `{"detail":"Not Found"}` / `{"detail":"Method Not Allowed"}` + `Allow`) | `http_layer.rs` | written (new) |
| `/docs`, `/redoc`, `/openapi.json` outside production | none | not ported (404) |

### Middleware (`main.py`, `middleware.py`, `errors.py`, `rate_limit.py`)

All were MISSING from the Rust service before this pass (only the intervals limiter existed) and are now in `http_layer.rs`:
CORS (Starlette `CORSMiddleware`: `WEB_ORIGIN` + `app://`, `file://`, `null`, loopback outside production; preflight 200 `OK` /
400 `Disallowed CORS ...`; `X-Request-Id, Retry-After` exposed; credentials; max-age 600), security headers (six, set when
absent), request id (inbound if 1..128 chars, else uuid4 hex; echoed; task-local for error bodies), 1 MiB `Content-Length`
cap (413 plain text / 400 `invalid content-length`), principal pre-verification (best effort, cached for the handler), default
rate limit, JSON 404/405. Order outermost-first as legacy: metrics (added last by `main`, so outermost: verified in
`main.rs::app`), CORS, security headers, request id, body cap, principal, rate limit.

### Rate limits (D-06; legacy numbers and scopes reproduced, bucket compatibility NOT)

| Scope | Legacy | Rust (`ratelimit.rs`) |
|---|---|---|
| default | `600/minute` per key via `SlowAPIMiddleware`, before auth, every matched route without its own limit | `http_layer::rate_limit_middleware`, same routes, same position |
| `POST /telemetry/beacon` | `120/minute` decorator (after 401/422) | `ApiState::enforce_route_limit` in `beacon.rs` after validation |
| `POST /telemetry/intervals` | `60/minute` decorator | same, in `api.rs::post_intervals` after validation |
| `GET /telemetry/export` | `10/minute` decorator (before `_range` and the admin check) | same, in `analytics.rs::export_route` after scope validation |
| key | `user:<id>` if verified, else `ip:<client ip>` skipping `TRUSTED_PROXY_HOPS` from the right of `X-Forwarded-For`, else peer, else `unknown` | `ratelimit::key_for` |
| store | `SLOWAPI_STORAGE_URI` or `REDIS_URL` or in-process; Redis failure fails open | `config.rate_limit_redis_url` (same precedence); fail open; in-process fallback capped at 4096 buckets |
| 429 | `{"error":{"code":"rate_limited","message":"too many requests","requestId":<inbound header or "">}}`, `Retry-After: 60` | rendered by `http_layer` the same way |

**Bucket compatibility.** Rust uses a fixed-window counter under `telemetry-svc:ratelimit:<method:route>:<key>:<minute>`
(atomic `INCR`+`EXPIRE`). slowapi/`limits` uses other key text and its own window strategy, so Rust and Python replicas do
not share buckets: during a mixed rollout a caller may use up to the sum (beacon 240, intervals 120, export 20, default
1200 per minute). The earlier Rust intervals limiter (`telemetry-svc:ratelimit:user:<id>:<window>`, 60/min, not per route) is
replaced by this one. Options A/B/C in `OWNER_DECISIONS_REGISTER.md` (section "Merged record: D-06 — Rate-limit budgets and bucket compatibility (task-svc first)") are untouched; nothing was chosen. Unconfirmed
slowapi assumptions are listed in REQUESTS.md QUESTIONS 2. `X-RateLimit-Limit|Remaining|Reset` are stamped on answered
requests; `Retry-After` on 2xx (stamped by slowapi) is not reproduced.

### Kafka consumer (`consumer.py`, `consumer_batch.py`, `event_map.py`, `event_mapping.py`)

Group `telemetry-svc`, topics `auth.events`, `task.events.v1`, `messaging.events.v1`, `notification.events.v1`,
`integration.events.v1`, `latest` offset reset, batches of 200 / 250 ms, claim in `consumed_events`, commit after the
transaction, seek-back + 1 s on transient failure, row isolation on SQLSTATE 22/23, `org.deleted` flush-then-purge, reconnect
1..30 s. Rust: `consumer.rs`, `event_mapping.rs`, `purge.rs`: re-read against the legacy this pass, no behavioural gap found.
**Stuck tracker lifecycle verified against the brief:** one `StuckTracker::new("telemetry-svc","telemetry-svc")` per consumer
task, created inside the spawned task and OUTSIDE the reconnect loop; `on_batch_fetched` after a fetch, `on_commit` after the
commits, `on_shutdown()` only after the loop exits on the deliberate shutdown signal (a connect failure or loop error only
continues the reconnect loop). No dead-letter topic exists in legacy and none was invented. The legacy CONSUMER span per message
is not ported (see Tracing).

### Workers and jobs

| Legacy | Rust | Status |
|---|---|---|
| `sweeper.py` (60 s, advisory xact lock, `ended_at = last_seen_at`, `timeout`) | `workers.rs::spawn_sweeper` | written |
| `jobs/rollup.py` roller (900 s, today + yesterday, late re-reconcile, meeting pull) and CLI | `workers.rs::spawn_roller`, `rollup_day`, CLI `rollup` | written |
| `jobs/prune.py` and CLI (partition drop, refuses un-rolled-up days, interval retention) | `workers.rs::prune`, CLI `prune [--dry-run]` | written |
| `meeting_sync.py`, `reconcile*.py`, `anomaly.py` | `meeting_sync.rs`, `reconcile.rs`, `reconcile_store.rs`, `anomaly.rs` | written; only UTC `ROLLUP_TIMEZONE` (D-T1) |
| `org_purge.py` (12 tables, `org_keys` last, DEK cache dropped) | `purge.rs` | written |
| `audit_forward.py` (file events after commit; setting events before commit) | `audit.rs`, `settings.rs` | written |

### Desktop sampler and browser-extension ingest-token paths

**Finding: the legacy tree has no such code.** Evidence (all under `services/telemetry-svc`):

* `app/routes/` contains `analytics`, `ingest` (the beacon only), `intervals`, `subject`, `timeline`; the only route decorators
  are the 12 listed above. There is no `/telemetry/tokens`, `/telemetry/agent/*`, `/telemetry/otlp/*` or `X-Ingest-Token`
  handling anywhere in `app/` (`grep -rn "ingest_token" app/` hits only `org_purge.py`).
* `ingest_tokens` exists as DDL (`0001_init.sql`, `0007_agent_provisioning.sql`: `kind` `extension|desktop`, `token_hash`
  sha256, `device_key`, `last_seen_at`, `agent_version`, `platform`, RLS in `0002_rls.sql`) and in the org purge list, nothing
  else. No issuance, hashing, validation, scoping or per-token rate limit exists to port.
* References to absent modules: `infra/observability/otel-collector.yaml` (activity logs exported to
  `http://telemetry-svc:8006/telemetry/otlp/logs` with `X-Ingest-Token`, naming "routes/agent.py" and "routes/otlp_bridge.py"),
  `tests/test_otlp_logs.py` (`app.otlp_logs`), `tests/integration/test_sessionizer.py` and `test_sessionizer_filtering.py`
  (`sessionizer.py`), comments in `ingest.py`, `rate_limit.py`, migrations 0005/0007/0008. The tests guard with
  `importorskip`. In this tree the collector's activity exporter would receive a 404 from the legacy service.
* The only "desktop sampler" path that exists is the **beacon with `source: "desktop"`** and OS-tracker events `app.focus` /
  `os.idle` (spans with `durationMs`), which `legacy_from_event` turns into `legacy_os` intervals (confidence 60 / 70). That is
  implemented in `beacon.rs::legacy_from_event` / `write_derived` (re-read against `intervals.py::legacy_from_event`).

Per the brief (no features the legacy lacks, no new auth scheme) nothing was invented. Rust keeps the table in the startup
forced-RLS check and in the purge, and answers the absent routes 404 as legacy does. **Decision needed:** whether another source
tree is the production truth (REQUESTS.md QUESTION 1) or the agent/OTLP-bridge feature is new work to specify.

### Tracing (`tracing.py`, `shared/tracing`)

`setup_tracing` is a no-op unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set; the owner-decision register (D-I8) records it is unset
in production, so legacy production emits no `traceparent` and exports nothing. (The production compose file is outside the
working copy and was not read; D-I8 is the evidence.) When set, legacy installs the W3C propagator,
FastAPI/SQLAlchemy/httpx/asyncpg instrumentation (server span per request, client spans for the task-svc, auth-svc and
messaging-svc calls) and a CONSUMER span per Kafka message; there is no Kafka producer in this service. Rust, `trace.rs`:
gated by the same variable (`trace::enable`), parses/validates an inbound `traceparent` (+ `tracestate`), opens the request's
server context (same trace, fresh span id; new sampled root when absent/invalid; parent sampling flag kept), and stamps a child
`traceparent`/`tracestate` on every outbound HTTP call (`trace::apply` in task attribution, both audit forwards, meeting sync;
a new root for the roller's background calls, as httpx would start). `trace::from_kafka_headers` implements
`extract_context`. **Not implemented:** span creation and OTLP export, DB spans, Kafka consumer spans (need OpenTelemetry
crates: REQUESTS.md NEW-CRATES-NEEDED). When the variable is unset nothing is emitted, identical to legacy production.

### Tables (`migrations/0001`..`0014`)

`org_keys`, `activity_events` (day partitions, `ensure_activity_partitions`), `user_sessions`, `activity_daily` (+`rec_*`),
`app_usage_daily`, `site_usage_daily`, `ingest_tokens`, `consumed_events`, `activity_sessions`, `client_event_claims`,
`beacon_batches`, `activity_intervals`, `org_tracking_settings`, `meeting_stints`, `meeting_sync_state`, `activity_devices`,
`activity_ingest_counters`. The Rust service runs the legacy migrations unchanged (`MIGRATIONS_DIR`, same lock key) and adds
none. **Bug fixed this pass:** `main.rs` listed `meeting_sync_state` in `require_forced_rls`, but migration 0014 deliberately
gives that table no RLS (no `org_id`; "system-owned ... under the service's bypass"), so the startup check would have refused
to start the service. Removed.

### Redis, config, auth

Redis: authz-version guard (`AUTHZ_REDIS_URL`/`REDIS_URL`, `RearmOnReject` kept, `authz_check_total` emitted by `bliss-authz`)
and the rate-limit store above. Config: every legacy setting is accounted for in `config.rs`; new this pass:
`rate_limit_redis_url` (`SLOWAPI_STORAGE_URI` > `REDIS_URL`); `LOG_LEVEL`, `WEB_ORIGIN`, `TRUSTED_PROXY_HOPS` and
`OTEL_EXPORTER_OTLP_ENDPOINT` are now consumed (they were parsed and ignored). Refused at startup: non-UTC `ROLLUP_TIMEZONE`
(D-T1), `DATA_KEK_PROVIDER=kms` (D-03). Auth: bearer JWT via `bliss-auth` with the shared authz guard; the legacy
`Principal.plan` is not carried (unused by telemetry).

## 2. Implemented / blocked / remaining

| Item | State |
|---|---|
| All 12 HTTP routes, middleware stack, JSON 404/405 | written, uncompiled |
| Intervals request validation in pydantic/FastAPI shape (field order, nested `loc`, `extra_forbidden`, `timestamp_offset`, model-validator errors; FastAPI order malformed-JSON 422 -> 401 -> 422 -> 429) | written this pass (`interval_wire.rs`; was a generic 422 with no `details`) |
| Rate limits: numbers and scopes | written; **bucket compatibility blocked on D-06** |
| Consumer, sweeper, roller, rollup/prune CLIs, purge, meeting sync, reconciliation, analytics | written (earlier passes), re-read this pass |
| `traceparent` propagation | written; span export needs new crates |
| Desktop sampler (beacon `source=desktop`, `app.focus`/`os.idle`) | written (it is the beacon path) |
| Ingest-token issuance/validation, `/telemetry/otlp/logs`, `/telemetry/agent/*` | **absent in legacy; not implemented; question to lead** |
| Non-UTC rollup zones | blocked on D-T1 |
| `chrono` policy | blocked on D-C1 (chrono is used by the intervals, beacon, timeline and workers code) |
| KMS KEK provider | refused at startup (D-03) |

## 3. Known differences from legacy (to confirm in a differential run)

* pydantic text approximations: JSON-syntax error text/position, datetime and UUID parse-reason text, `datetime.fromisoformat`
  coverage in the beacon's `occurredAt`.
* `HEAD` on a `GET` route is answered by axum (legacy 405); `/docs`, `/redoc`, `/openapi.json` 404.
* `Retry-After` is not stamped on 2xx; no `http_request_size_bytes`/`http_response_size_bytes`.
* Bucket text and window algorithm of the limiter differ from slowapi (D-06).
* A handler panic is not turned into the 500 envelope (no `CatchPanicLayer`).
* Logging is `tracing` JSON, not the structlog renderer.
* Legacy gap copied: the org purge omits `meeting_stints`, `activity_devices`, `activity_ingest_counters`.

## 4. Files

New this pass (all `STATUS: written without a compiler`): `src/trace.rs`, `src/ratelimit.rs`, `src/http_layer.rs`,
`src/interval_wire.rs`, `REQUESTS.md`. Changed: `src/api.rs` (limiter replaced, `post_intervals` rewritten, `authenticate`
reuses the pre-verified principal and the resolved request id), `src/main.rs` (middleware stack, readiness envelope, logging
filter, trace gate, forced-RLS list fix), `src/config.rs`, `src/beacon.rs`, `src/analytics.rs`, `src/settings.rs`,
`src/audit.rs`, `src/meeting_sync.rs`, `src/consumer.rs` (doc only), `src/lib.rs`, this report. Earlier uncompiled files:
`activity.rs`, `analytics.rs`, `anomaly.rs`, `audit.rs`, `beacon.rs`, `consumer.rs`, `event_mapping.rs`, `meeting_sync.rs`,
`purge.rs`, `reconcile.rs`, `reconcile_store.rs`, `session_device.rs`, `sessions.rs`, `settings.rs`, `timeline.rs`,
`validate.rs`, `workers.rs`, `tests/{analytics,beacon,consumer,settings,timeline}.rs`, `tests/common/mod.rs`. The Redis
integration test moved from `api.rs` to `ratelimit.rs` under the same name, so `tests/run-redis-tests.sh` is unchanged.
Unit tests written, unexecuted: `trace`, `ratelimit`, `http_layer` (origin policy), `interval_wire`, `config`. No test drives
the assembled middleware stack over HTTP; that needs a compiled harness.

## 5. Owner-decision blockers

* **D-06** (rate-limit bucket compatibility): blocked = sharing buckets with Python replicas; the limiter itself runs.
* **D-C1** (chrono), **D-T1** (time zones): unchanged.
* **Tracing crates**: span export needs a new-crate approval (register item D-I8 treats tracing as deferred workspace-wide).
* Legacy-absent agent / ingest-token / OTLP-bridge feature: needs an owner statement (REQUESTS.md QUESTION 1).

## History (superseded claims)

An earlier increment had a compiled slice (intervals ingest, settings read, 60/min limiter) reported at that time with
`cargo check`, clippy, 5 unit tests and PostgreSQL/Redis runs passing. The code has changed substantially since and none of
that evidence applies to the current tree. The 2026-11-20 and 2026-11-23 source-only sections of the previous version of this
document are folded into the tables above (the previous text is not otherwise preserved).


---

## Merged record: telemetry-svc requests to the lead

> **Former file:** `rust-services/telemetry-svc/REQUESTS.md` (last modified 2026-11-25, SHA-256 `c5d2e0e904c7606a…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

All source in this crate is uncompiled and untested. Nothing below was applied by the implementing agent.

### LOCK-EDITS

Dependency names added or removed in `telemetry-svc/Cargo.toml` by the 2026-11-23 (second) pass: **none added, none removed.**
The new modules (`trace.rs`, `ratelimit.rs`, `http_layer.rs`, `interval_wire.rs`) use only crates the manifest already
lists: `axum`, `bliss-auth`, `bliss-config` (now also `bliss_config::py::is_production` from `api.rs`), `bliss-error`,
`bliss-kafka` (`consumer::Header` in `trace.rs`), `bliss-redis`, `chrono`, `reqwest`, `serde_json`, `tokio`
(`task_local!`), `tracing-subscriber` (`EnvFilter`, already built with `env-filter`), `uuid` (v4 for random span ids).

Earlier passes (already recorded in the service report): `bliss-crypto` (feature `postgres`) added; `uuid` gained `v4`.
Please re-verify that `Cargo.lock` lists `telemetry-svc`'s dependency edges accordingly.

### SHARED-CRATE-REQUESTS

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

### NEW-CRATES-NEEDED

* **OpenTelemetry spans** (only if the owner wants spans, not just `traceparent` propagation; production runs with
  `OTEL_EXPORTER_OTLP_ENDPOINT` unset per register item D-I8): `opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp`
  (gRPC, which pulls `tonic`/`prost`), and `tracing-opentelemetry` (or direct tracer use) for server, client, DB and Kafka
  CONSUMER spans; `opentelemetry-http` for header carriers. `trace.rs` implements everything that needs none of them
  (parse/validate/propagate `traceparent` + `tracestate`, child span ids, Kafka header extraction).
* `tower-http` (`CatchPanicLayer`) would turn a handler panic into the legacy `500 internal_error` envelope; not needed for
  parity of any tested path, sticky-svc has the same gap.
* chrono (D-C1) and a time-zone crate (D-T1) remain owner decisions, unchanged from the earlier report.

### QUESTIONS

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
