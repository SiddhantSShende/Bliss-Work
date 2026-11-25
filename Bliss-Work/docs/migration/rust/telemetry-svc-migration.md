# telemetry-svc Python-to-Rust migration

Status: **IMPLEMENTATION_IN_PROGRESS**. No differential parity or production
readiness claim is made.

## Legacy functionality matrix

| Legacy route / workflow | Rust status | Evidence or remaining work |
|---|---|---|
| `POST /telemetry/beacon` | Not implemented | Beacon validation, session counters, and server-derived interval conversion remain in Python only. |
| `POST /telemetry/intervals` | Partial implementation | Rust authenticates, applies the per-user 60/minute limit, validates and attributes batches, enforces tracking/device/daily quotas, deduplicates, writes under tenant RLS, and returns legacy-shaped acknowledgements. Python/Rust live API differential and Redis limiter integration tests are not run. |
| `GET /telemetry/settings` | Partial implementation | Rust reads the tenant setting and applies the legacy defaults. No differential test. |
| `PUT /telemetry/settings` | Not implemented | Update validation, authorization, audit and setting-change behavior remain missing. |
| `GET /telemetry/members` | Not implemented | Member roster/activity aggregation remains missing. |
| `GET /telemetry/members/{user_id}/timeline` | Not implemented | Timeline pagination, reconciliation and authorization remain missing. |
| `GET /telemetry/members/{user_id}/sessions` | Not implemented | Session listing and visibility-window behavior remain missing. |
| `GET /telemetry/members/{user_id}/summary` | Not implemented | Per-member analytics, reconciliation and response parity remain missing. |
| `GET /telemetry/org/summary` | Not implemented | Organization aggregation and role checks remain missing. |
| `GET /telemetry/export` | Not implemented | Export query, limits, and response parity remain missing. |
| Health/readiness/metrics | Baseline implemented | Rust exposes `/healthz`, `/readyz`, and `/metrics`; no full observability parity claim. |

## Legacy workflow matrix

| Workflow | Rust status | Required parity work |
|---|---|---|
| Auth/JWKS/AuthzGuard | Partial foundation | Shared auth and authorization guard are wired to the implemented routes. Verify all route roles, denial envelopes, audience behavior, and live Python parity. |
| Interval ingestion and task attribution | Partial implementation | PostgreSQL integration tests pass; Redis-backed authorization caching and live API differential remain outstanding. |
| Kafka consumer (`auth.events`, `task.events.v1`, `messaging.events.v1`, `notification.events.v1`, `integration.events.v1`) | Not implemented | Preserve manual commit-after-DB-commit ordering, deduplication, retry/seek-back, reconnect and `org.deleted` purge semantics. |
| Session sweeper | Not implemented | Port stale-session closure, advisory coordination, counters and shutdown behavior. |
| Rollup and reconciliation | Not implemented | Port meeting-stint sync, overlap/recovery, interval reconciliation and late-arrival handling. |
| Retention/prune | Not implemented | Preserve partition drops, rollup safety gates and interval retention windows. |
| Organization purge | Not implemented | Port the consumer-triggered purge with forced-RLS-safe system scope. |
| At-rest encryption | Not implemented | Verify Python ciphertext and key lookup through `org_keys` against `bliss-crypto`; do not transform existing ciphertext. |
| Integrations | Partial | Task attribution is called with internal service authentication. Messaging meeting-sync and auth audit forwarding are not implemented. |

## Current Rust slice

Interval ingestion accepts the legacy `cursor_primary` payload and validates
the 200-item batch bound, client-time skew, interval duration/age, states,
evidence, and task attribution. Invalid task attribution is stripped and
`FOCUS` is downgraded to `ACTIVE`; inability to validate tasks returns 503 so
the client can retry. IDs are deterministic UUIDv5 values scoped by org, user,
device, source and client interval ID. Writes, device registration and quota
accounting execute in a tenant transaction, with unique-conflict retries
reported as duplicates. Tracking-disabled and device/quota refusals retain the
legacy acknowledgement shape.

`POST /telemetry/intervals` uses a 60-per-user fixed-minute limiter. When a
Redis URL is configured it uses the shared atomic increment-with-expiry
operation; Redis errors fail open and are logged, and an in-process counter is
used when Redis is not configured. The local fallback caps its active buckets
at 4096 and fails open for additional users rather than growing without bound.
This does not yet establish cross-pod rate-limit parity during Redis outages.
The shared `Principal` now carries the verified JWT `sid` as an optional
session identifier; Rust persists it in the additive `auth_session_id` column
while leaving legacy `session_id` null, matching the Python insert path.

## Files changed in the current increment

- `rust-services/telemetry-svc/src/api.rs`
- `rust-services/telemetry-svc/src/intervals.rs`
- `rust-services/telemetry-svc/src/config.rs`
- `rust-services/telemetry-svc/src/main.rs`
- `rust-services/telemetry-svc/src/lib.rs`
- `rust-services/telemetry-svc/Cargo.toml` and `Cargo.lock`
- `rust-services/telemetry-svc/tests/postgres.rs`
- `rust-services/telemetry-svc/tests/run-postgres-tests.sh`
- `rust-services/telemetry-svc/tests/run-redis-tests.sh`
- `rust-services/crates/bliss-auth/src/authenticate.rs` and its auth parity/test fixtures
- `rust-services/task-svc` test principal fixture
- This report, `MIGRATION_STATUS.md`, and the master tracker

## Validation executed

- `cargo check -p telemetry-svc --locked`: pass.
- `cargo clippy -p telemetry-svc --all-targets --locked -- -D warnings`: pass.
- `cargo test -p telemetry-svc --locked`: 5 passed; 2 PostgreSQL tests and 1
  Redis test ignored by the default runner.
- `telemetry-svc/tests/run-postgres-tests.sh`: 2 passed against isolated
  PostgreSQL, including deduplication, cross-tenant forced-RLS denial,
  session-link behavior, task-attribution fallback, quota and device limits.
- `telemetry-svc/tests/run-redis-tests.sh`: 1 passed against isolated Redis 7;
  verified that separately instantiated limiters share the user bucket and
  retain user isolation.
- `cargo test -p bliss-auth --locked`: 13 passed; one live-Redis JWT parity test
  ignored because its throwaway Redis runner was not run.
- `cargo test -p task-svc --locked`: 3 passed; 2 PostgreSQL integration tests
  ignored by the default runner.
- No Kafka, live Python/Rust API differential, crypto interoperability,
  background-worker, Docker, or workspace-wide gate was executed for this
  increment.

## Source written, NOT compiled or tested (2026-11-20)

No build is permitted on the production host, so the following exists only as source and counts toward no status step.

- **`PUT /telemetry/settings`** (`src/settings.rs`, wired in `src/api.rs`) from `routes/intervals.py` `write_settings`, `intervals.py`
  `put_settings`/`setting_changes` and `audit_forward.py` `forward_setting_events`: org_admin only; body validated like the pydantic model
  (`extra="forbid"`, lax bool, int 60..3600, every failing field reported); the upsert and the audit report to auth-svc's
  `/internal/audit/org-setting-events` share one transaction and the write commits only if auth-svc confirms (fails closed: no secret,
  unreachable, any answer but 200, `rejected` truthy -> 403, `written + duplicates != events` -> 503; a malformed answer is the legacy 500).
  One audit event per changed field with a random `eventId`; empty request metadata is omitted; client IP is the LAST `X-Forwarded-For`
  entry, else the socket peer.
- **Config:** `AUTH_INTERNAL_BASE` (default `http://auth-svc:8001`) and `AUTH_INTERNAL_TOKEN` (required in production and must not start with
  `dev-internal-token`, as the legacy validator). `ApiState` gained `auth_internal_base` / `auth_internal_token`; the existing `task_client`
  (3 s timeout) is reused for the audit call. `uuid` gained the `v4` feature.
- **Tests, not executed:** 5 unit tests in `settings.rs`; `tests/settings.rs` (3 real-PostgreSQL tests against an in-process fake auth-svc:
  confirmed change audited then committed, refusal/outage/short confirmation/no secret leave the setting unchanged, duplicates count and a
  no-op needs no audit call). `tests/run-postgres-tests.sh` now runs `postgres` and `settings`.
- **Beacon ingestion** (2026-11-20, source only). Legacy mapped: `routes/ingest.py`, `sessions.py`, `ingest.py`, `security_mirror.py`,
  `session_device.py`, `schemas.py` (`Beacon`, `BeaconEvent`, `BeaconAck`), the legacy-derived part of `intervals.py` and `audit_forward.py`
  (`forward_file_events`, `file_audit_event`). Rust: `src/beacon.rs` (route `POST /telemetry/beacon`, validation, workflow, legacy-derived intervals),
  `src/sessions.rs` (open/touch/close with server-decided credit: elapsed-time cap, first-beat cap, session-flood withholding, closed-session replacement),
  `src/activity.rs` (clock clamp, claim table, savepointed insert with missing-partition recovery, security mirror with a UUIDv5 id, Python-compatible sorted
  ASCII detail JSON, `isoformat`), `src/audit.rs` (file-event forwarder: after commit, any non-confirmation is a 503, 400/422 and missing secret are logged only),
  `src/session_device.rs` (device label, /24 and /48 IP prefix), `src/validate.rs` (nested-location pydantic errors). One transaction: batch claim, session,
  events + mirrors, derived intervals (skipped when the org's interval tracking is off), close on `ended`, commit; then the audit call.
  Org and user come from the token only; categories a client may claim are navigation/engagement/app/site/security; client-named `file.*` actions are dropped.
- **Config / state:** `DATA_MASTER_PASSPHRASE`, `DATA_MASTER_SALT`, `DATA_BLIND_INDEX_KEY` (shared cryptor, installed by `main`), `FIRST_BEAT_MAX_CREDIT_MS`,
  `MAX_NEW_SESSIONS_PER_MINUTE`, `MAX_CLOCK_SKEW_FUTURE_SECONDS`, `MAX_CLOCK_BACKDATE_SECONDS`, `PARTITION_DAYS_AHEAD` (legacy names and defaults);
  `ApiState` gained `limits` and an optional `cryptor`; `bliss-crypto` (feature `postgres`) added to the crate and, by hand, to `Cargo.lock`.
- **Tests, not executed:** unit tests in `beacon.rs`, `activity.rs`, `sessions.rs`, `audit.rs`, `session_device.rs`, `validate.rs`; `tests/beacon.rs` (6 real-PostgreSQL tests:
  capped first beat with encrypted events, retried batch not credited or stored twice, file-open mirror and post-commit audit with a stable event id,
  audit failure -> 503 with rows already committed, `ended` and swept-session replacement, tracking-off and org isolation). `run-postgres-tests.sh` runs it.
- **Deliberately NOT ported:** the beacon's slowapi `120/minute` per-user budget (owner decision D-06). Approximations to confirm in a differential run:
  pydantic's JSON-syntax error text and position, `datetime.fromisoformat` coverage (RFC 3339 and common naive forms only), IPv6 text with scope ids.
- **Observation:** the existing `/telemetry/intervals` limiter (60/minute, Redis INCR) was built before D-06 was recorded; it should be revisited under D-06.
- **Reconciliation engine** (source only): `src/reconcile.rs` (the ONLY place source precedence is decided: per-device best source, cross-device union by strength, server inference only for unobserved instants, MEETING as an overlay from `server_meeting` stints, totals and the hour heatmap; ties broken exactly as Python's `min`), `src/anomaly.rs` (data-quality indicators), `src/reconcile_store.rs` (pairwise `unnest(orgs, uids)` reads, compute, `rec_*` upserts, `rollup_reconciled`, `rollup_late`). Local-time arithmetic is behind a `ZoneRules` trait; only UTC and fixed offsets are implemented, and **`config.rs` now refuses any `ROLLUP_TIMEZONE` other than UTC** until D-T1 (the existing Rust interval ingest handled any zone through PostgreSQL; this makes the whole service consistent and fail-closed).
- **Analytics routes** (`src/analytics.rs`, from `routes/analytics.py`, `analytics_dto.py`, `analytics_sql.py`): `GET /telemetry/members/{user_id}/summary`, `GET /telemetry/org/summary` (org_admin; member set unions today's live sources; batched queries; response slimmed exactly like the legacy `response_model_exclude`), `GET /telemetry/export` (scope `member|org`, 20,000-row cap, reconciled vs legacy columns). Today is reconciled live for a member's own summary. NOT ported: the export's slowapi `10/minute` (D-06).
- **Timeline routes** (`src/timeline.rs`, from `routes/timeline.py`, `timeline_helpers.py`, `cursor.py`): `GET /telemetry/members` (roster, org_admin), `.../{user_id}/timeline` and `.../{user_id}/sessions` (keyset pagination on `(occurred_at|started_at DESC, id DESC)`, opaque unpadded base64url cursor with the strict canonical decode, 7-day visible window enforced server-side, `outside` filter, heartbeat and file-mirror rows hidden except under `security`, undecryptable detail renders as absent). Reading another member needs org_admin (`resolve_subject`).
- **Kafka consumer** (`src/consumer.rs`, `src/event_mapping.rs`, from `consumer.py`, `consumer_batch.py`, `event_map.py`, `event_mapping.py`): group `telemetry-svc` on the five legacy topics, `auto.offset.reset=latest` (via a new additive `Consumer::with_offset_reset` in `bliss-kafka`), batches of 200 / 250 ms, claim-based dedup in `consumed_events`, manual commit only after the transaction, seek-back plus 1 s pause on transient failure, row-by-row isolation of permanently rejected rows (SQLSTATE 22/23, not a missing partition), `org.deleted` flushing pending rows first and never dedup-claimed, reconnect backoff 1-30 s, graceful shutdown. **The legacy consumer has no dead-letter topic**; none was invented: a permanently bad row is logged, counted (`telemetry_events_skipped_total{reason}`) and skipped. Not ported: OpenTelemetry spans and the stuck-consumer tracker. A live-broker suite (rebalance, outage, commit round trip) is NOT written.
- **Workers** (`src/workers.rs`, `src/meeting_sync.rs`, `src/purge.rs`): sweeper (advisory-locked, closes at `last_seen_at`), roller (meeting pull, yesterday and today, late re-reconcile), `rollup_day`, `prune` (refuses to drop a day that was never rolled up, per org, and for sessions at both endpoints), meeting-stint pull from messaging-svc (cursor with overlap, never backwards, failures recorded in `meeting_sync_state`, no fallback to client claims), org purge (12 tables in one transaction, `org_keys` last, DEK cache dropped). `main.rs` starts consumer, sweeper and roller and shuts them down gracefully; new CLI subcommands `rollup` and `prune` replace `python -m app.jobs.*` (a refused prune exits non-zero).
- **Tests, not executed:** unit tests in every new module (reconcile, anomaly, store compute, analytics assembly, cursor, mapping, consumer grouping, workers, meeting sync with an in-process feed); real-PostgreSQL suites `tests/analytics.rs` (3), `tests/timeline.rs` (4), `tests/consumer.rs` (3); `tests/common/mod.rs` is the shared harness; `run-postgres-tests.sh` runs all of them.
- **Remaining telemetry gaps:** differential run against the legacy image (nothing compared yet); a live-broker consumer suite; slowapi budgets (D-06: beacon 120/min, export 10/min, intervals 60/min exists as an INCR limiter); non-UTC rollup zones (D-T1); `chrono` policy (D-C1); `/telemetry/intervals` task attribution already exists. Not examined: the desktop sampler and browser-extension ingest paths (`ingest_tokens`, `routes/ingest.py` token variants) beyond the beacon.

## Gaps and readiness

The beacon and settings-write routes, member/timeline/session/analytics/export
routes, Kafka processing, workers, retention, org purge, encryption, Redis
authorization-cache integration tests and live differential validation remain
incomplete. Keep the service at
**IMPLEMENTATION_IN_PROGRESS**. Legacy Python and deployment definitions remain
unchanged rollback paths. There has been no production database change, secret
change, deployment, or traffic switch.

## Shared observability wiring, 2026-11-23 (source only; never compiled or run)

* `bliss_http_metrics::install_recorder()` replaces the plain Prometheus recorder and `bliss_http_metrics::instrument(router)` is the outermost layer, publishing `http_requests_total{handler,method,status}`, `http_request_duration_seconds`, `http_request_duration_highr_seconds` and `http_requests_inprogress` with the legacy names, labels (route TEMPLATE or `none`; never a concrete path) and buckets. Nine alert expressions read `http_requests_total`.
* The Kafka consumer publishes `kafka_consumer_oldest_inflight_event_age_seconds` and `kafka_consumer_last_commit_timestamp_seconds{service="telemetry-svc",topic,consumer_group}` through one `StuckTracker` that spans reconnects and is zeroed only on deliberate shutdown (`PythonConsumerStuckOnOneEvent` has `for: 30m`).
* `bliss-authz` now publishes `authz_check_total{service,result}` by default (`AuthzFailClosed`, `AuthzDegradedFallback`).
* Not ported: `http_request_size_bytes` / `http_response_size_bytes`. The earlier note in this document that the stuck-consumer tracker is not ported is superseded by this section. Validation: none yet; the Cargo.lock edits are manual.

