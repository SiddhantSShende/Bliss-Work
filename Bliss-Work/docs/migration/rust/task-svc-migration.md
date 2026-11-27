# task-svc Python-to-Rust migration

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `rust-services/task-svc/REQUESTS.md` | [task-svc requests to the lead](#merged-record-task-svc-requests-to-the-lead) | `e8bad0182b8a2e33` |


Status: **IMPLEMENTATION_IN_PROGRESS**

Selected as the next independent migration: no D-01/D-02/messaging crypto
owner decision blocks its core implementation.

## Implemented baseline

- JWT/JWKS and authz guard startup.
- Legacy task-svc migration execution.
- Forced-RLS startup verification.
- Tenant-scoped project and task reads.
- Project create/list through `projects` and `org_keys`.
- Task inbox read through `task_assignees` and encrypted task columns.
- Assignee lifecycle routes for acknowledge, complete, ignore, and leave.
- Conditional state transitions, idempotent repeats, conflict responses, and
  deadline expiry to `MISSED`; assignment updates and corresponding
  `task.events.v1` outbox events commit atomically.
- Health, readiness and Prometheus metrics.
- Non-root Docker image and non-production Compose overlay.

## Source written but NOT compiled or tested (2026-11-20)

Comments workflow, ported from `services/task-svc/app/routes/tasks_comments.py`. **No compiler was run**: the only
available host is production, where builds are prohibited after the 2026-11-20 disk incident, and the owner has said
not to build until the migration is finished. Treat everything in this section as unverified until it has been compiled
and run in an isolated development environment. It does not change the service status.

- `GET/POST /api/v1/tasks/{task_id}/comments` and `GET/POST /api/v1/tasks/{task_id}/comments/{comment_id}/replies`
  (`rust-services/task-svc/src/comments.rs`, wired in `src/app.rs`).
- Behaviour captured from the legacy handlers: keyset cursor `base64url("<isoformat>|<id>")` on `(created_at, id)`;
  limits 3/20 (comments) and 10/50 (replies); newest-first comments, oldest-first replies; two-level threads only;
  404 for a missing task, another org's task, or a non-participant; body 1..=4000 characters, all-whitespace rejected,
  never trimmed; body encrypted with the org DEK; `task.comment_created` event is signal-only with a sorted member list,
  enqueued in the same transaction; FastAPI-order checks (malformed JSON 422, auth, field 422, access 404, cursor 400).
- Tests written, not executed: 6 unit tests in `comments.rs` and 6 real-PostgreSQL tests in `tests/comments.rs`
  (encryption at rest, pagination and cursor stability, replies and two-level limit, cross-org and non-participant
  denial with no writes, atomic signal-only event, cursor-after-access order, FORCE RLS). `tests/run-postgres-tests.sh`
  now runs both test files.
- Dependency change: `base64 = "0.22"` added to `task-svc` and to its `Cargo.lock` entry by hand (the version is already
  locked for other crates); `--locked` must be confirmed to accept it.
- Known divergences to confirm in a differential run: pydantic `json_invalid` position/message approximated; non-JSON
  content types are treated as JSON; cursor timestamp parser is stricter than Python's `fromisoformat` (invalid dates such
  as Feb 30 reach PostgreSQL and return 500, not 400); `limit` accepts trimmed integers only; an invalid UUID in a path or
  cursor returns 500, mirroring the existing transition routes and the asyncpg behaviour.

### Reviews, reassignment, messaging client (source only, same limitation)

- **Reviews** (`src/reviews.rs`): `POST /api/v1/tasks/{task_id}/assignees/{assignee_id}/review`. Sender-only (404 unknown
  task, 403 otherwise), 409 until COMPLETED, re-post overwrites, review text encrypted, `task.reviewed` signal-only event.
  Shared pydantic-shaped body validation lives in `src/validate.rs` (strings, optional bounded ints, per-field error list).
- **Reassignment** (`src/reassign.rs`): `POST .../tasks/{task_id}/reassign` (COMPLETED rows win; otherwise unanimous
  LEFT/IGNORED; active, MISSED and past-deadline refused; `FOR UPDATE` serialises double clicks; `reassign_count` bumped)
  and `POST .../tasks/{task_id}/assignees/{assignee_id}/reassign` (COMPLETED/LEFT/IGNORED member only; does not bump
  `reassign_count`, as in the legacy SQL). Emits `task.assigned` per reopened row with decrypted title/description and the
  member list; project-channel membership is synced after commit and only sets `projectChannelSyncFailed` on failure.
- **Shared**: `src/events.rs` (`task_assigned` with the legacy optional `members`/`channelId`/`channelName` keys, key order
  pinned by test), `src/task_context.rs` (`_task_context`), `src/messaging.rs` (messaging-svc internal client: create project
  channel, fetch members, sync members; `X-Internal-Token`, no redirects, 2 s connect, 5/10 s total, no retries, 503 for
  transport errors and 502 for unexpected statuses, as the legacy `httpx` calls; 2 in-process HTTP tests).
- **Config**: `MESSAGING_INTERNAL_BASE` (default `http://messaging-svc:8004`) and `MESSAGING_INTERNAL_TOKEN` (required in
  production, like the legacy validator). `AppState` gained a `messaging` client; `reqwest` (workspace) added to the
  crate and, by hand, to the `Cargo.lock` entry.
- Tests written, not executed: unit tests in `validate.rs`, `reviews.rs`, `events.rs`, `reassign.rs`, `messaging.rs`;
  `tests/reassign.rs` (5 real-PostgreSQL tests: reopen rules and review preservation, refusals and no-write guarantee,
  allocator/org/invalid-id denial, single-member route, channel-sync failure after commit). A shared harness is now in
  `tests/common/mod.rs` and `tests/comments.rs` uses it; `run-postgres-tests.sh` runs `postgres`, `comments`, `reassign`, `availability`.
- **Availability** (`src/availability.rs`): `GET /api/v1/tasks/availability` (counts for SENT/ACKNOWLEDGED only, hidden set,
  `canManage`), `POST .../availability/hidden` and `DELETE .../availability/hidden/{user_id}` (org_admin only, idempotent,
  204; pydantic-shaped 422 for a bad `userId` or path UUID). `tests/availability.rs`: 2 real-PostgreSQL tests (open-status
  counts and cross-org isolation; idempotent hide/unhide scoped to the org). *(Superseded 2026-11-23: the limiter now exists in `src/middleware.rs`, see the final section.)*
### Deadlines and schedules (source only, same limitation)

- **Deadline sweeper** (`src/deadlines.rs`, from `deadlines.py`): `miss_assignments` (guarded UPDATE of SENT/ACKNOWLEDGED to MISSED plus one
  `task.missed` outbox event per row in the same transaction), `sweep_due_deadlines` (`FOR UPDATE SKIP LOCKED`, batches of 50, tasks marked
  swept even if nobody was left, suspended organizations from the authz guard skipped), `sweep_until_idle` (20 batches per poll) and a
  2-second worker. `main.rs` now starts the worker and shuts it down gracefully (SIGINT/SIGTERM), which the Rust binary did not do before.
  Documented deviation: a non-UUID suspended-org flag is skipped with a warning instead of failing the sweep.
- **Schedules** (`src/schedules.rs`, from `schedules.py`): `GET /api/v1/tasks/schedules` (the caller's ACTIVE schedules, decrypted, deadline
  rule read back as stored, assignees via `json_agg`), `DELETE .../{schedule_id}` and `PATCH .../{schedule_id}` (409 when the new time is not
  before a one-off's deadline). The `nextRunAt` ISO-8601 parser is hand-written for fixed offsets (no library); approximations are listed in
  the file header (numeric input rejected, pydantic's exact messages not reproduced).
- Tests written, not executed: unit tests in both modules; `tests/deadlines.rs` (3 real-PostgreSQL tests including four racing sweepers) and
  `tests/schedules.rs` (3 tests). `run-postgres-tests.sh` now also runs `deadlines` and `schedules`.
- **Blocked on a decision, not written:** `resolve_deadline`, schedule creation, and the schedule worker's recurrence maths need a time-zone
  library; see [D-T1](OWNER_DECISIONS_REGISTER.md#merged-record-d-t1--time-zone--dst-library-for-task-svc-deadline-and-recurrence-rules) (also adds a supply-chain approval). **Rate limits** (including `/tasks/export`
  15/minute) wait for [D-06](OWNER_DECISIONS_REGISTER.md#merged-record-d-06--rate-limit-budgets-and-bucket-compatibility-task-svc-first).

### Participants and internal routes (source only, same limitation)

- **Participants** (`src/participants.rs`, from `routes/participants.py`): `POST /api/v1/tasks/{task_id}/assignees` (channel members resolved through
  messaging-svc before the transaction; named people must be ACTIVE org members; each person once as canonical UUID text; max 500 per call;
  never a completed task or after the deadline; channels attached to the task; `task.assigned` per new assignee with channel tagging; project-channel
  sync after commit; the caller must be the sender or an active participant) and `DELETE .../assignees/{assignee_id}` (allocator only, never yourself;
  `task.withdrawn` with status version + 1; the path segment is echoed as given). `messaging.rs` gained `resolve_channel_members` (ids and channel name).
  `tests/participants.rs`: 3 real-PostgreSQL tests with an in-process fake messaging-svc.
- **Internal routes** (`src/internal.rs`, from `internal_attribution.py` and `tasks_write.py`): `POST /api/v1/internal/tasks/attribution` (the route
  telemetry-svc already calls; `extra="forbid"`, 1..=100 ids; own-org tasks the person sent or is still on, everything else silently absent; the body org is the
  RLS context) and `DELETE /api/v1/internal/tasks/by-title/{title}?org_id=&username=` (one org only; 100-candidate cap; decrypt-and-compare;
  `task.deleted` per deleted assignee; legacy snake_case result keys). Both use `X-Internal-Token` = `TASK_INTERNAL_TOKEN` in constant time, failing closed
  (new `internal_token` config, required in production, new `bliss-internal-auth` dependency edited into `Cargo.lock` by hand); body/query validation (422)
  comes before the token check (401 / 403), as in FastAPI. `tests/internal.rs`: 2 real-PostgreSQL tests.
- **Observation, not changed:** `main.rs::auth_middleware` runs `verify_bearer` on EVERY request (including `/healthz` and the internal-token routes) and the
  handlers verify again; harmless to results but double work and extra guard bookkeeping for token-less internal calls. Worth removing when the first build exists.
- **Superseded by the next section** (consumer, purge, outbox worker, task reads, project routes and immediate task creation are now written, source only).

- Unchecked assumptions to confirm on first build: `/assignees/me/...` static routes versus `/assignees/{assignee_id}/...`
  parameter routes in axum (matchit) routing; `sqlx` binding of `smallint` and enum casts used in the tests.

## Kafka, workers, reads, projects and creation (source only, 2026-11-20, same limitation)

None of this has been compiled, run or tested (no Cargo on the production host; owner: "do not build till the migrations is finished").
Implementation status and validation status are separate: all of it is **implemented-unverified**.

| Area | Rust | Legacy |
|---|---|---|
| Kafka consumer (group `task-svc`, topics `auth.events` + `messaging.events.v1`, earliest; `user.created`, `user.deactivated/reactivated/removed`, `channel.member.joined`, `org.deleted`; own tx and `consumed_events` claim per handler; commit once per fetch; seek-back + 1->30 s backoff; give up after 8 attempts with `event_handle_dead_lettered`, **no DLQ topic because legacy has none**; malformed JSON skipped; reconnect backoff) | `src/consumer.rs` | `app/consumer.py` |
| Org purge (9 tables in FK order, one system-scope tx, idempotent, then crypto DEK cache purge; `consumed_events` has no `org_id` and is not purged; no Redis/Kafka state in legacy) | `src/purge.rs` | `app/org_purge.py`, `shared/org_purge_tables` |
| Outbox worker (shared crate `bliss-outbox-worker`: advisory lock `taskboard:task:outbox-drain`, bounded batch 100, ack before `mark_published`, only the refused row charged an attempt, 600 attempts / 1 MiB quarantine, 0.5 s poll, 30 s backoff cap, graceful shutdown) wired in `main.rs` with the consumer | `crates/bliss-outbox-worker`, `src/main.rs`, `src/config.rs` (`KAFKA_BROKERS`, Kafka security) | `app/outbox.py`, `outbox_dlq.py` |
| `GET /tasks/inbox`, `/tasks/sticky`, `/tasks/assigned`, `/tasks/{id}/detail`, `/tasks/sent` | `src/reads.rs` | `routes/tasks_read.py` |
| `GET/POST /projects`, `/projects/by-name`, `/projects/{id}`, `POST /projects/{id}/complete`, `/projects/{id}/channels`; `resolve_or_create_project`, `link_channels_to_project` | `src/projects.rs` | `routes/projects_read.py`, `projects_write.py`, `projects.py` |
| `POST /tasks` for `allocation: "NOW"` (legacy and Smart Task Allocation modes, recipient resolution, org-member check, idempotency, outbox events, project channel sync) | `src/create.rs` | `routes/tasks_write.py`, `allocation.py` |

### Divergences found and corrected in the earlier Rust baseline

The first-generation Rust routes did not match the legacy contract and were REPLACED, not extended:
* `/tasks/inbox` returned a flat 6-field `TaskDto` without paging; legacy returns the full `StickyTaskDTO` with `limit`/`offset`.
* `GET /projects` had no visibility rule, a nullable `channelId`, no `channelIds`, no paging; `POST /projects` took only a name and answered 200 (legacy: names + `channelIds`, each validated against messaging-svc, answers 201).

### Deliberately NOT implemented (owner decisions never taken on the owner's behalf)

* **D-T1 (timezone library):** `allocation: "SCHEDULED"` / `"RECURRING"` creation answers **501**; `scheduledFor` / `recurrence` content is not validated; the schedule worker, `resolve_deadline` and recurrence expansion remain unwritten. No UTC or fixed-offset substitute.
* **D-06 (rate-limit bucket compatibility):** no rate limit on export or elsewhere.
* **D-C1 (date-time crate):** timestamps are read and written through PostgreSQL casts/`to_char`. `POST /tasks` accepts `deadlineAt` only as ISO-8601 with an explicit zone; pydantic's other lax forms (numeric epochs, odd separators) answer 422 with approximate messages. The request fingerprint's `deadlineAt` serialization (six fractional digits only when non-zero) is **unverified** against a captured legacy fingerprint: a mismatch would make a retry spanning the cutover a 409. Needs the differential test first.
* Differences accepted and documented in the code: one timestamp per request for a task's `task.assigned` events; per-row decrypt instead of the legacy off-loop batch (same plaintext); consumer OpenTelemetry spans and stuck-consumer tracker not ported (observability only).

### Hand-edited lockfile

`Cargo.lock` was edited by hand for `bliss-outbox-worker` (new), and for task-svc's new dependencies `bliss-kafka`, `bliss-outbox-worker`, `sha2`. The first real `--locked` build may reject any mistake there; fix by regenerating on a dev host.

### Tests written (never run)

`tests/consumer.rs` (real PostgreSQL: user projection and dedup, membership ordering, safe skips, 8-attempt give-up ledger, org purge isolation and idempotency, channel-join retroactive assignment and outbox event) and unit tests in `consumer.rs`, `purge.rs`, `reads.rs`, `projects.rs`, `create.rs`, `bliss-outbox-worker`. **No PostgreSQL tests exist yet for `reads.rs`, `projects.rs`, `create.rs`** (their handlers are axum-coupled; extracting `(db, cryptor, principal)` cores is needed first) and none for the outbox drain loop against a real database. Those are validation gaps, recorded here rather than hidden.

## Remaining work (as of 2026-11-20; superseded by the final section, which lists what is still open)

- Scheduled/recurring creation, `resolve_deadline` and the schedule worker (blocked on D-T1).
- Task analytics (4 routes) and export (rate limit blocked on D-06).
- PostgreSQL tests for reads/projects/create and the outbox drain loop; a broker-backed consumer test.
- Exact at-rest crypto parity for all task/project ciphertext.
- Live Python/Rust API differential tests and real Redis/Kafka suites.
- Transition HTTP-level authentication, error-shape and concurrent-request
  differential coverage.

## Evidence

- Legacy task-svc unit suite: **216 passed** with isolated Redis and complete
  edge/Caddy fixtures.
- `cargo test -p task-svc --locked`: **3 passed, 0 failed**; 2 PostgreSQL
  integration cases were ignored by the normal package runner.
- `task-svc/tests/run-postgres-tests.sh`: **2 passed, 0 failed** against an
  isolated throwaway PostgreSQL instance. The existing project/task FORCE RLS
  test passed, and the lifecycle integration test verified all four transitions,
  repeat-action idempotency, invalid-transition conflicts, cross-org denial,
  deadline-to-`MISSED` processing, and one outbox event per successful transition.
- `cargo fmt -p task-svc`: passed. A workspace-wide `cargo fmt --all -- --check`
  reported pre-existing formatting differences in unrelated shared Kafka and
  ws-gateway files; those files were not reformatted.
- `cargo clippy -p task-svc --all-targets --locked -- -D warnings`: passed.
- Earlier evidence remains: legacy Python tests **216/216**, and the task-svc
  Docker image was built. These are not Rust differential-parity evidence.
- No live API differential, Kafka/Redis integration, crypto-interoperability,
  complete API, or full parity gate has passed. Status remains
  **IMPLEMENTATION_IN_PROGRESS**; no production deployment or traffic change.

## Shared observability wiring, 2026-11-23 (source only; never compiled or run)

* `bliss_http_metrics::install_recorder()` replaces the plain Prometheus recorder and `bliss_http_metrics::instrument(router)` is the outermost layer, publishing `http_requests_total{handler,method,status}`, `http_request_duration_seconds`, `http_request_duration_highr_seconds` and `http_requests_inprogress` with the legacy names, labels (route TEMPLATE or `none`; never a concrete path) and buckets. Nine alert expressions read `http_requests_total`.
* The Kafka consumer publishes `kafka_consumer_oldest_inflight_event_age_seconds` and `kafka_consumer_last_commit_timestamp_seconds{service="task-svc",topic,consumer_group}` through one `StuckTracker` that spans reconnects and is zeroed only on deliberate shutdown (`PythonConsumerStuckOnOneEvent` has `for: 30m`).
* `bliss-authz` now publishes `authz_check_total{service,result}` by default (`AuthzFailClosed`, `AuthzDegradedFallback`).
* Not ported: `http_request_size_bytes` / `http_response_size_bytes`. The earlier note in this document that the stuck-consumer tracker is not ported is superseded by this section. Validation: none yet; the Cargo.lock edits are manual.



## Complete re-audit and completion pass, 2026-11-23 (source only; nothing compiled, run or tested)

This section supersedes earlier statements that analytics, export, scheduled/recurring creation, the schedule worker,
rate limits and the HTTP middleware stack were missing. STATUS of every file below: written without a compiler; never
compiled or executed. Everything is **implemented-unverified**.

### Legacy map (whole service)

| Legacy | Rust | Status |
|---|---|---|
| `main.py` app, lifespan, `/healthz`, `/readyz` (3 s DB bound), `/metrics`, CORS, docs off in prod | `main.rs`, `app.rs`, `middleware.rs` | implemented (readyz timeout and the whole middleware stack added in this pass) |
| `middleware.py` RequestID / SecurityHeaders / BodySizeLimit / Principal | `middleware.rs` (`request_id_middleware`, `security_headers_middleware`, `body_size_middleware`, `auth_middleware`) | **added** (was missing entirely) |
| `rate_limit.py` slowapi (600/min default, export 15/min, hide/unhide 60/min, user-else-IP key, 429 body, `Retry-After`, fail open) | `middleware.rs::rate_limit_middleware`, `limit_for` | **added**, legacy numbers and scope, NOT bucket-compatible (D-06 open) |
| Starlette 404/405 `{"detail":..}` | `middleware.rs::json_not_found_middleware` | added |
| `auth.py` (verify once per request, reused by the dependency) | `main.rs` + `app.rs::CachedAuth` + task-local `VERIFIED` | fixed: handlers previously verified the token a second time per request |
| `routes/tasks_write.py` create (NOW) | `create.rs` | implemented earlier |
| `routes/tasks_write.py` create (SCHEDULED / RECURRING), `_insert_schedule`, `schemas.RecurrenceSpec/DeadlineRuleSpec/_validate_allocation` | `deferred.rs`, `create.rs` | **added**; only `recurrence.deadline` zone checks blocked by D-T1 (501) |
| `routes/tasks_write.py` internal delete-by-title, `internal_attribution.py` | `internal.rs` | audited equivalent |
| `routes/tasks_read.py`, `transitions.py`, `reviews.py`, `availability.py`, `projects_*.py`, `projects.py`, `participants.py`, `reassign.py`, `tasks_comments.py`, `schedules.py` | `reads.rs`, `app.rs`, `reviews.rs`, `availability.rs`, `projects.rs`, `participants.rs`, `reassign.rs`, `comments.rs`, `schedules.rs` | implemented earlier; re-audited (below) |
| `routes/tasks_analytics.py` (4 routes) | `analytics.rs` | **added** |
| `routes/tasks_export.py` | `export.rs` | **added** |
| `schedule_worker.py` | `schedule_worker.rs` | **added** |
| `deadlines.py` `resolve_deadline`, `DeadlineRule` | `deadline_rules.rs` (+ trait `TimeZoneResolver`) | **added**; DAYS / FIXED_TIME blocked by D-T1 |
| `deadlines.py` sweeper / `miss_assignments` | `deadlines.rs` | implemented earlier |
| `consumer.py`, `org_purge.py`, `outbox.py`/`outbox_dlq.py` | `consumer.rs`, `purge.rs`, `bliss-outbox-worker` + `main.rs` | audited; fixes below |
| `jobs/prune_event_tables.py` | `maintenance.rs`, `task-svc prune-event-tables [--dry-run]` | **added** (outbox 7 d published-only, consumed_events 30 d, idempotency_keys 1 d) |
| `config.py` (prod validators) | `config.rs` | fixed: DATA_* sentinels, `taskboard` role, `DATA_KEK_PROVIDER` != dev refused, `DATA_KEK_VERSION` honoured, `TB_ENV` trimmed, `WEB_ORIGIN`, `TRUSTED_PROXY_HOPS`, `SLOWAPI_STORAGE_URI`/`REDIS_URL`, `LOG_LEVEL` |
| `tracing.py` OpenTelemetry, request-size metrics | not ported | observability only |

### New modules

* `calendar.rs`: the ONLY Rust-side calendar arithmetic. **D-C1 governs it** (if a date-time crate is approved this file is replaced by it).
  Contents: epoch-day conversions, leap years, weekdays, `date.fromisoformat` / `datetime.fromisoformat` (Python 3.13 forms), wall-clock
  field arithmetic, and the recurrence maths (`next_occurrence`, `first_occurrence`, `latest_due_occurrence`). Own unit tests in-file.
  The schedules/create pydantic datetime readers reuse its primitives.
* `deadline_rules.rs`: `trait TimeZoneResolver` (`is_known_zone`, `to_local`, `to_utc` with the Python `zoneinfo fold=0` contract written in the
  module docs), `UnconfiguredResolver` (answers `Unavailable` to everything; no library, no UTC stand-in), `DeadlineRule`, `resolve_deadline`.
* `deferred.rs`: pydantic-shaped validation of `scheduledFor` / `recurrence` / `recurrence.deadline` and the `task_schedules` insert.
* `schedule_worker.rs`: claim (`FOR UPDATE OF s SKIP LOCKED`, suspended orgs excluded in SQL), materialize (task, channels, assignees, outbox events, project-channel
  sync, advance/complete), 60 s in-memory parking, grace skip of stale occurrences, 1 s poll, graceful shutdown.
* `analytics.rs`, `export.rs`, `middleware.rs`, `maintenance.rs`.

### Analytics and date arithmetic (D-C1)

All overview date maths is PostgreSQL: range defaults, swap, 400-day cap, the equal-length previous window (`RANGE_SQL`), the zero-filled day series
(`generate_series`), every `(ts AT TIME ZONE 'UTC')::date` bucket. Rust only decides whether `from`/`to` is a valid `date.fromisoformat` text
(`calendar::parse_iso_date`; invalid means "absent", as legacy). Percentages are f64 with the Python formulas. Known approximations: invalid
`channel_id` UUID answers 404 (legacy forwards it to messaging-svc), project-ranking ties ordered by project id (legacy order undefined), "today" is the DB clock.
`tests/analytics_export.rs` (`#[ignore]`d, real PostgreSQL) pins the range SQL and prepares the export SQL for every scope/bound combination.

#### Overview delta 2026-11-25 (legacy `tasks_analytics.py` change)

Ported: `allTime` query param (pydantic lax bool, 422 `bool_parsing` otherwise; `from` ignored; start = earliest task visible to the caller via
`ALL_TIME_RANGE_SQL`, same project/member scope, clamped to `to`, no 400-day cap/swap; previous window empty so deltas/trends are null);
Project Performance = tasks in window UNION `status='ACTIVE'` UNION `COMPLETED` with `completed_at` in window (`open_projects_sql`; non-admin held to
`_AUTHORIZED_PROJECT`), never truncated (`OVERVIEW_PROJECTS_LIMIT` removed), whole-history completed/total for projects included only by the latter two
(`lifetime_project_sql`), null `trendPct` for them, order = tasks desc, case-folded name, id. Approximation: `casefold` covers the common
`str.casefold()` cases only. Unit tests: ranking/trend/bool/SQL-shape in `analytics.rs`; `#[ignore]`d PostgreSQL tests in `tests/analytics_export.rs`
(compiled, not run: no PostgreSQL available without docker). The legacy integration tests (`test_workspace_overview_analytics.py`) that seed data have no
Rust equivalent yet.

### Findings of the whole-service re-audit (real gaps found, now fixed)

1. No request-id, security-header, body-size, CORS, 404/405-JSON or rate-limit layer existed. Added (`middleware.rs`).
2. Bearer verification ran twice per request (middleware and handler), double-counting `authz_check_total`. Fixed by `CachedAuth`.
3. The outbox publisher used the Go-compatible partitioner; legacy aiokafka is murmur2. Fixed (`Partitioner::Murmur2`, as auth/integrations/sticky).
4. Production config validators for `DATA_*` secrets, the `taskboard` role and the KEK provider were missing. Fixed.
5. `/readyz` had no 3 s bound. Fixed.
6. The consumer reconnected without backoff after a consume-loop error. Fixed (doubling backoff; a loop that ran 60 s resets it).
7. Transition events kept an empty `user_projection.username` instead of falling back to the token username. Fixed.
8. Create-project name `strip()` missed U+001C..U+001F. Fixed (`py_strip`).
9. `jobs/prune_event_tables.py` had no Rust equivalent. Added.
10. `deadlineAt` was only ever compared in PostgreSQL; for SCHEDULED it is now compared with `scheduledFor` as in `_validate_allocation`.

Audited equivalent (no change): transitions, reads, projects, availability, reviews, events (key order and optional keys), consumer handlers and SQL, purge, outbox
parameters, participants, reassign, comments, internal routes. Accepted differences remain as listed in earlier sections.
Low-impact differences NOT changed: ids echoed in canonical lowercase (legacy echoes the raw path string) in events, Kafka key and some responses; `Uuid::parse_str` is stricter
than Python `uuid.UUID` for odd hyphen positions; `postgresql+asyncpg://` URLs are not accepted; trailing-slash redirects (FastAPI 307) answer 404; OpenTelemetry not ported;
`DATA_DEK_CACHE_TTL_SECONDS` is not read (the crate default is used).

### Corrected claim about D-T1

The D-T1 packet lists "the schedule worker's `next_run` computation for DAILY/WEEKLY/MONTHLY series" as zone-dependent. In the legacy source it is not: `next_occurrence` /
`first_occurrence` / `_latest_due_occurrence` operate on the UTC-aware datetimes asyncpg returns (`timedelta`, `replace`, `weekday()`, `.date()` are all UTC), so they are
implemented here without any zone data (`calendar.rs`). Only the items in the next section need a resolver.

### Exactly what each open decision blocks

* **D-T1 (time-zone library)** blocks, and only blocks:
  1. `POST /tasks` with `recurrence.deadline` (any kind): the `timeZone` "must be a valid IANA time zone" check and, for FIXED_TIME, the comparison with the series start in that zone.
     Such requests answer **501** after all other validation (they cannot be accepted, because an unvalidated zone would later park the schedule forever).
  2. `resolve_deadline` for `RELATIVE`+`DAYS` and `FIXED_TIME` rules in the schedule worker: those occurrences fail, roll back and are **parked and retried every 60 s** (nothing is created with a
     wrong deadline). `RELATIVE`+`MINUTES`/`HOURS` need no zone and work. SCHEDULED tasks and RECURRING series without a deadline rule are fully implemented. Rows already holding
     DAYS/FIXED_TIME rules (created by the Python service) are therefore not served until a resolver exists.
  Unblock: one `impl TimeZoneResolver` plus one line in `main.rs` (`zones`); the contract (fold=0: gap resolves forward, ambiguity to the first occurrence) is in `deadline_rules.rs`.
  Also open from the telemetry packet: `ROLLUP_TIMEZONE` for telemetry-svc.
* **D-06 (rate-limit compatibility)**: a limiter IS shipped, reproducing the legacy numbers and scope (see `middleware.rs` header). What D-06 still blocks: bucket sharing with running Python replicas
  (during a mixed rollout a caller has separate Rust and Python counters, up to 2x), the owner's temporary stricter budgets (option C), the fail-open vs fail-closed choice for export, and whether
  `X-RateLimit-*` must match slowapi byte for byte (they are emitted on every limited route with the slowapi names). Assumption to confirm on the legacy image: a route with its own `@limiter.limit` is not
  also charged against the 600/minute default (the slowapi source is not in the repository); `limit_for` is the one place to change.
* **D-C1 (chrono policy)** blocks nothing functional. It governs `calendar.rs`; replacing it with an approved crate is a contained change. The `deadlineAt`/`scheduledFor` fingerprint serialization remains unverified against a
  captured legacy fingerprint (see the earlier section).

### Tests written (never run)

Unit tests in `calendar.rs` (epoch maths, ISO forms, recurrence rules, backlog skip), `deadline_rules.rs` (fake zone with a spring-forward transition), `deferred.rs` (every RecurrenceSpec / DeadlineRuleSpec rule, allocation rules),
`analytics.rs`, `export.rs`, `middleware.rs`, `schedule_worker.rs`, `config.rs`, `create.rs`; `tests/analytics_export.rs` (PostgreSQL). **No PostgreSQL test exists for the schedule worker
or the analytics routes' full handlers** (they need the AuthFlow/Redis and messaging fakes); that is a validation gap.

### Contract observations for other services

* Topic `task.events.v1`, key = task id, partitioner murmur2; consumer group `task-svc` on `auth.events` + `messaging.events.v1`.
* Schedule worker calls messaging-svc `GET /internal/channels/{id}/members?orgId&callerId` (5 s) and `POST` member sync with `X-Internal-Token` = `MESSAGING_INTERNAL_TOKEN`.
* Rate-limit Redis keys: `task-svc:ratelimit:<label>:<user:ID|ip:ADDR>:<minute>` (NOT slowapi's); store from `SLOWAPI_STORAGE_URI` else `REDIS_URL`.
* Unchecked axum assumptions: `Router::layer` also wraps the fallback and `MatchedPath` is set for route layers; matchit routing of `/tasks/analytics/overview` vs `/tasks/{task_id}/...` (no backtracking assumed).

### Uncompiled files of this pass

New: `src/calendar.rs`, `src/deadline_rules.rs`, `src/deferred.rs`, `src/schedule_worker.rs`, `src/analytics.rs`, `src/export.rs`, `src/middleware.rs`, `src/maintenance.rs`, `tests/analytics_export.rs`.
Changed: `src/app.rs`, `src/main.rs`, `src/config.rs`, `src/lib.rs`, `src/create.rs`, `src/schedules.rs`, `src/consumer.rs`, `src/projects.rs`, `src/reads.rs`, `src/deadlines.rs`, `tests/run-postgres-tests.sh`.


---

## Merged record: task-svc requests to the lead

> **Former file:** `rust-services/task-svc/REQUESTS.md` (last modified 2026-11-25, SHA-256 `e8bad0182b8a2e33…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

### LOCK-EDITS

None in this pass: no dependency name was added to or removed from `task-svc/Cargo.toml`. (Earlier source-only passes hand-edited the
`task-svc` lock entry for `base64`, `reqwest`, `bliss-internal-auth`, `bliss-kafka`, `bliss-outbox-worker`, `sha2`; the first real `--locked`
build must confirm them.) This pass only uses crates already in the manifest: `tokio` (`time`, `task_local!`), `tracing-subscriber` (`EnvFilter`),
`bliss-kafka` (`partitioner::Partitioner::Murmur2`), `bliss-redis`, `thiserror`.

### SHARED-CRATE-REQUESTS

1. A shared rate-limit crate (suggested `bliss-ratelimit`): sticky-svc, integrations-svc and task-svc now each carry a copy of the fixed-window Redis `INCR`
   limiter (`middleware.rs` here adds per-route budgets). One crate with the key rule (`user:` else hop-skipped `ip:`), the 429 body, `Retry-After`, `X-RateLimit-*`,
   fail-open and the in-process fallback would remove the copies and give D-06 one place to change.
2. A shared request-id / security-headers / body-size / CORS middleware set for the Python-compatible services (identical copies in sticky-svc and task-svc).
3. `bliss-kafka` `stuck::StuckTracker` lifecycle verified against the brief: one tracker per consumer task created outside the reconnect loop, `on_shutdown()` only on deliberate stop (task-svc `consumer.rs`); no change requested.

### NEW-CRATES-NEEDED

* Pending owner decision D-T1: one time-zone crate (`jiff` or `chrono-tz`, or the PostgreSQL option) implementing `deadline_rules::TimeZoneResolver`
  (3 methods; the `fold=0` contract is in that file's docs). Needs the supply-chain approval and `deny.toml`/`audit.sh` updates.
* Pending owner decision D-C1: if the owner wants `calendar.rs` replaced by a crate, `chrono` (already in the lock for telemetry-svc and integrations-svc) or `time`/`jiff`.

### QUESTIONS

1. D-06: is a route with its own slowapi decorator (`/tasks/export`, hide/unhide) ALSO charged against the 600/minute default? Implemented as "no" (`middleware::limit_for`).
2. Confirm the legacy runtime zone is UTC (naive `from`/`to` export bounds are read as UTC, as asyncpg encoded them).
3. D-T1: confirm production schedules with `DAYS`/`FIXED_TIME` deadline rules exist (they stay parked in Rust until a resolver is configured); and the production `ROLLUP_TIMEZONE` for telemetry-svc.
4. `DATA_KEK_PROVIDER=kms` / Vault Transit is refused at startup by the Rust service (not ported). Is production on `dev`?
5. Should `DATA_DEK_CACHE_TTL_SECONDS` be honoured (needs `bliss-crypto` to accept a TTL from config; the crate default is used)?
