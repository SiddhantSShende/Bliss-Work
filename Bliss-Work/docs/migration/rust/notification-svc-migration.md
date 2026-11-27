# notification-svc: Go -> Rust migration

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `rust-services/notification-svc/REQUESTS.md` | [notification-svc: requests to the lead](#merged-record-notification-svc-requests-to-the-lead) | `5e70ab77ad8c60e1` |


**STATUS: written without a compiler; never compiled or executed.** Nothing below claims that the code builds, passes a test or matches
the legacy byte for byte; "intended to match legacy `file:line`" is the strongest statement made. Source: `rust-services/notification-svc/`
(new workspace member `notification-svc`, to be listed by the lead; see its `REQUESTS.md`). Legacy: `services/notification-svc` (Go, chi, pgx,
kafka-go, shared `jwtauth` / `authzver` / `kafkaauth`). Migrations are in `services/notification-svc/internal/db/migrations` (7 files, no
`services/notification-svc/migrations` directory exists); the Rust image copies them to `/migrations` and `bliss-db`'s runner applies them with the same
`taskboard:migrations` lock and `schema_migrations` ledger.

## Owner decision D-02 (notification part): OPEN, legacy behaviour ported behind a boundary

Implemented exactly as legacy, behind `src/repo.rs` (all SQL) and `src/access.rs` (the scope boundary):

* no RLS policy, no `FORCE ROW LEVEL SECURITY`, no `require_forced_rls` call, no policy migration;
* a recipient lists, counts and marks read the notifications addressed to them from EVERY organisation (`recipient_id` predicate only; the
  token's org is never a filter; the org is used only for the `notification.read` event and its outbox `org_id`);
* `device_tokens` registration upserts on the globally unique `token` and rewrites `org_id`/`user_id`/`device_id` (cross-user reassignment kept), after
  deleting the caller's other token for the same `(user_id, device_id)`; unregister is scoped to the caller; invalid-token cleanup is by token; org
  purge deletes by `org_id`.

Scope used: HTTP routes run in `Access::User` (tenant transaction binding `app.org_id` AND `app.user_id`, so a future recipient-keyed policy would be
satisfied); consumer, purge, outbox, readiness, retention and the push dispatcher's token lookup/cleanup run in `Access::System`
(`CrossOrgWorker`). With no policy today the scope changes nothing about visible rows.

**Exactly what is blocked until the owner answers** (decision form rows 4-6): (a) any RLS policy on `notifications` / `device_tokens` / `outbox` /
`consumed_events` (and so the startup `require_forced_rls` check); (b) whether device-token reassignment across users may stay (if yes it should move
to a narrowly authorised operation instead of `Access::User`; if no, `register_device` changes); (c) organisation-deletion and retention scope per table
(today: purge deletes notifications, UNPUBLISHED outbox rows and device tokens; `consumed_events` is not purged by org because it has no org column;
published outbox rows and `consumed_events` age out through the retention job); (d) whether notifications become org-keyed. Nothing else is blocked:
every route, consumer and worker is implemented.

## Legacy map

| Legacy | Rust | Status |
|---|---|---|
| `cmd/server/main.go` (startup, 10 s drain, config validation, Kafka security check, FCM optional/fail-loud, migrations, workers) | `src/main.rs`, `src/config.rs` | implemented; port FIXED 8003; `MIGRATIONS_DIR` (default `/migrations`) is new |
| `internal/config` | `src/config.rs` | implemented (empty env value = unset; same defaults and error order) |
| `internal/db` (pool 10, migration ledger + advisory lock) | `bliss-db` + `main.rs` | via the shared crate (MinConns 2 and idle timeout have no equivalent) |
| `internal/httpapi/httpapi.go` routes | `src/api.rs` | implemented, see Routes |
| `internal/httpapi/devices.go` | `src/api.rs` (`parse_register_device`, handlers) | implemented |
| `internal/httpapi/metrics.go` | `bliss_http_metrics::go` (`http_requests_total{method,path,status}`, `http_request_duration_seconds{method,path}`, default buckets, `/metrics` excluded) | implemented via shared crate; see differences |
| `shared/jwtauth` middleware | `api_auth_layer` over `bliss_auth::Authenticator` | implemented; see differences |
| `shared/authzver` with `AllowAdmins()` | `bliss_authz::AuthzGuard`, `GuardOptions{allow_admins: true}` (label `go-http`, policy `ProbeAfterWindow` = the Go twin) | implemented |
| `internal/events` | `src/events.rs` | implemented (topics, types, kinds, consumed shapes, two produced events) |
| `internal/consumer/consumer.go` (+ `billing.go`, `billingnotice.go`, `orgdelete.go`, `poison.go`) | `src/consumer.rs`, `src/text.rs` | implemented |
| `internal/orgadmins` | `src/orgadmins.rs` | implemented |
| `internal/outbox` | `bliss-outbox-worker` + `Repository::enqueue_outbox` (stores `org_id`) | implemented through the shared worker |
| `internal/push/{fcm,dispatcher,message,store}.go` | `src/push.rs`, `src/repo.rs` | implemented; FCM behind trait `Sender`, `reqwest` + `ring` suffice (no new crate) |
| `cmd/prune-event-tables` | `src/prune.rs`; `notification-svc prune-event-tables [--dry-run]`, also selected by program name `prune-event-tables` | implemented |
| `internal/tracing` (OTel) | none | NOT ported (no OTel crate in the workspace; see below) |
| `*_test.go` | `src/**` unit tests and `tests/postgres.rs` (`#[ignore]`d, `tests/run-postgres-tests.sh`) | pure logic covered; Go DB/HTTP/Kafka tests not ported one-for-one |

## Routes (legacy `httpapi.go` Router)

| Route | Contract kept |
|---|---|
| `GET /healthz` | `{"status":"ok","version":IMAGE_TAG or "dev"}\n` |
| `GET /readyz` | 200 `ready` (text/plain), or 503 error envelope `database unreachable` after a 3 s bound |
| `GET /metrics` | open, not counted |
| `GET /api/v1/notifications` | no `limit`/`cursor` -> bare array, LIMIT 200; otherwise `{"items","nextCursor"}` page (default 10, max 50, 400 `invalid notification page size` / `invalid read filter` (only `true`/`false`) / `invalid notification cursor`); keyset on `(created_at,id) DESC`; cursor = unpadded base64url of `{"createdAt":RFC3339Nano UTC,"id":uuid}`; item keys `id,kind,text,taskId,channelId,conversationId,messageId,callId,read,createdAt` with `null` for absent ids, `createdAt` = `2006-01-02T15:04:05.000Z` truncated to milliseconds by PostgreSQL |
| `GET /api/v1/notifications/unread-count` | `{"unreadCount","tasksUnreadCount"}` (`kind LIKE 'TASK\_%'`) |
| `POST /api/v1/notifications/read-all` | 204; one id-less `notification.read` event only if a row changed |
| `POST /api/v1/notifications/read-by-tasks` | body `{"taskIds":[...]}` (64 KiB, max 200, each a UUID) -> `{"updated":n}`; one event per flipped row |
| `POST /api/v1/notifications/read-by-target` | exactly one of `conversationId`/`channelId`/`callId` (4 KiB) -> `{"updated":n}` |
| `POST /api/v1/notifications/{id}/read` | 204; 404 `notification not found`; 400 `invalid notification id`; event only on a real change |
| `POST /api/v1/devices` | validation and messages as `parseRegisterDevice` (deviceId 8-128, token 20-4096 without whitespace, platform `android`, appVersion <= 64); 200 `{"pushEnabled":bool}` |
| `DELETE /api/v1/devices` | `deviceId` or `token` required; 204, idempotent |

There are **no internal (`X-Internal-Token`) routes** and **no rate limiter** in the legacy service, so none was written (D-06 does not apply: there is no
bucket scope or number to reproduce). `AUTH_INTERNAL_TOKEN` is only the outbound credential for the admins lookup. Error shapes are the Go ones:
handlers answer `{"error":{"code","message","requestId"}}` (not `{"detail":...}`); the bearer middleware answers Go `http.Error` bodies
(`text/plain`, `{"error":"missing bearer token"|"invalid token"|"<authz code>"}\n`). Unknown path is chi's `404 page not found\n` (text/plain); wrong method
is axum's 405 (empty body, `Allow`). Security headers, CORS (credentialed echo, desktop origins always, loopback while `WEB_ORIGIN` is not https, preflight
204 with `Max-Age: 600`) and `X-Request-Id` (kept up to 128 bytes, else a hyphenated UUIDv4) are reproduced.

## Kafka

| What | Value (cited from legacy) |
|---|---|
| Consumer group | `notification-svc` (`consumer.New`) |
| Topics consumed | `task.events.v1`, `auth.events` (org.deleted, org.delete_*, billing.notice), `messaging.events.v1`, `billing.events.v1` (`events.go`) |
| Start offset for a partition with no commit | `latest` (kafka-go `LastOffset`), so a new topic is not replayed |
| Produced | `notification.events.v1` through the outbox (key = recipient id): `notification.created` (type, eventId, orgId, occurredAt, notificationId, recipientId, kind, text, optional taskId/channelId/conversationId/messageId/callId) and `notification.read` (type, eventId, orgId, occurredAt, recipientId, optional notificationId) |
| Dead letter | `notification.events.v1.dlq`: raw bytes and key of an unparseable / invalid-id message, produced after the batch transaction committed |
| Batching | up to 200 messages, 25 ms linger, one transaction, offsets committed after it; permanent PG error (class 22, 23502/23503/23514) -> re-project one message per SAVEPOINT and dead-letter only the offender; anything else transient -> nothing committed |
| Dedup | `consumed_events(event_id)`; per-recipient ids are UUIDv5(NameSpaceURL, `eventId:recipient`); billing-svc events (no `eventId`) hash `rawBytes:recipient` |
| Event -> kind | task.assigned/acknowledged/completed/ignored/left/withdrawn -> `TASK_*`; channel.member.joined -> `CHANNEL_ADDED`; channel.renamed -> push only (`CHANNEL_RENAMED`, never stored); message.created -> `DM_MESSAGE`; channel.message.created -> `CHANNEL_MESSAGE` / `CHANNEL_CREATED`; call.scheduled/ring/started/ended/missed -> `MEETING_*`, `CALL_ADDED`, `CALL_MISSED`; billing.notice -> `SUBSCRIPTION_NOTICE`; org.delete_* -> `ORG_DELETE_*`; billing `membership.*` -> `MEMBERSHIP_*` (admins via auth-svc `GET /internal/v1/orgs/{org}/admins`, lookup failure is transient) |
| Org deletion | `org.deleted` deletes the org's notifications, its unpublished outbox rows and its device tokens (idempotent, not dedup-guarded) |
| Outbox | claim 100, advisory-lock single drainer, `FOR UPDATE SKIP LOCKED`, 1 MiB oversize quarantine, 600 attempts quarantine, broker ack before `published_at` |

### Subscription guard, 2026-11-25 (legacy `consumer/topics.go`)

At every (re)connect the loop asks the broker which topics exist (`bliss_kafka::topics::list_topics`, librdkafka metadata over the same TLS/SASL
config; 5 attempts x 2 s apart, 5 s per probe) and subscribes only to those (`topics::split_subscribable`; when none exists the full list is kept; when the
broker cannot be asked it subscribes to all after logging `could not verify kafka topics; subscribing to all`). Dropped topics are logged at ERROR with
the legacy message, and a watcher polls every 30 s. **Deviation:** legacy called `stop()` (process exit, supervisor restarts it); here the watcher wakes the
consume loop, which drops its client and re-runs the resolution in-process (log text `a missing kafka topic now exists; restarting to subscribe to it`
kept verbatim). Tests: `topics.rs` unit tests (the three Go `topics_test.go` cases plus fake-lister tests of retry/fallback/shutdown/watcher). Not run
against a real broker (the Go `topics_kafka_test.go` equivalent is not ported: it needs `KAFKA_TEST_BROKERS`).

## Differences from the legacy (all deliberate or forced; none verified at runtime)

1. **Consumer abandon**: legacy stopped the whole process (`c.stop()`) so the restart redelivered; this port seeks every partition back and retries in-process.
2. **Single outbox drainer** (shared worker's advisory lock) instead of concurrent `SKIP LOCKED` drainers. The outbox payload is read back as `jsonb` text, as in
   legacy (PostgreSQL-normalised, not byte-identical to the Go `json.Marshal` output; semantically the same).
3. **Metrics**: `instrument` is outermost (brief), so handler 500s and CORS preflights are counted (legacy: not). Unmatched routes are labelled `unmatched` (legacy `other`);
   the `method` label is bounded (legacy raw). Go runtime/process collectors of `promhttp` are not exposed. New, from the brief's rules:
   `kafka_consumer_oldest_inflight_event_age_seconds` / `kafka_consumer_last_commit_timestamp_seconds{service="notification-svc"}` and `outbox_dead_lettered_total`.
4. **Auth**: `bliss-auth` requires `iat` and `sub` (PyJWT semantics; auth-svc mints both) where Go `jwx` required only `exp`; a missing `org_id` is `invalid token` in both.
   An unreachable JWKS is 401 `invalid token` (as Go) although `bliss-auth` reports 503 internally. A scheme other than exactly `Bearer ` (case-sensitive) is `missing bearer token`, as Go.
5. **Not ported**: OpenTelemetry (spans, W3C propagation on Kafka headers; no OTel crate in the workspace), the legacy per-request `authdiag` log lines (marked TEMPORARY),
   the panic recoverer (no `tower-http`), the 10 s `ReadHeaderTimeout`, Go `slog` line format (JSON via `tracing-subscriber`; the `bliss-observability` slog logger is available if wanted).
6. **Go `json` leniency** is reproduced by hand (`src/gojson.rs`): case-insensitive keys, `null` = zero value, wrong-typed field = malformed, trailing data after the first value ignored for request
   bodies. Differences: invalid UTF-8 inside a JSON string is an error here (Go substitutes U+FFFD); a request body over its limit is a 400 (devices: Go truncated silently at 8 KiB).
7. **Postgres role**: `bliss-db` refuses a `BYPASSRLS`/superuser role outside `TB_ENV=development` (see QUESTIONS in `REQUESTS.md`).
8. `GET` also answers `HEAD` in axum; chi answers 405.
9. The retention job is a subcommand of the one binary (also reachable under the legacy program name `prune-event-tables`, installed as a second copy in the image).

## Uncompiled files (all of them)

`rust-services/notification-svc/`: `Cargo.toml`, `Dockerfile`, `Dockerfile.dockerignore`, `deploy/docker-compose.rust.yml`, `REQUESTS.md`,
`src/{lib,main,config,access,repo,api,consumer,events,gojson,rfc3339,text,push,orgadmins,prune}.rs`, `tests/common/mod.rs`, `tests/postgres.rs`,
`tests/run-postgres-tests.sh`. Unit tests are in the `#[cfg(test)]` modules of `gojson`, `rfc3339`, `config`, `events`, `text`, `repo`, `push`, `orgadmins`, `consumer`, `api`, `prune`.

## Remaining / unverified

* Compile, clippy, run all unit tests; run `tests/postgres.rs` on a throwaway database.
* Differential run against the Go service (list pagination and cursors, JSON escaping, error bodies, CORS, the full consumer event matrix, dedup ids against Go `uuid.NewSHA1`).
* Real FCM against a test Firebase project (RS256 signing via `ring` needs a PKCS#8 RSA key, as the legacy did); Kafka (DLQ, seek-back, `latest` start) and auth-svc admins lookup integration.
* Observability: dashboards/alerts that select `http_requests_total{path="other"}` or Go runtime metrics.


---

## Merged record: notification-svc: requests to the lead

> **Former file:** `rust-services/notification-svc/REQUESTS.md` (last modified 2026-11-25, SHA-256 `5e70ab77ad8c60e1…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

STATUS: everything in this package was written without a compiler; nothing was compiled or executed.

New workspace member to list in `rust-services/Cargo.toml`: **`notification-svc`**.

### LOCK-EDITS

Package `notification-svc` (new). Path dependencies on shared crates: `bliss-auth`, `bliss-authz`,
`bliss-config`, `bliss-db` (feature `system-scope`), `bliss-http-metrics`, `bliss-kafka`,
`bliss-observability`, `bliss-outbox-worker`, `bliss-redis`.

External crates (all already in `Cargo.lock`; the lead adds the `notification-svc` dependency edges):

| Dependency | Requirement | Note |
|---|---|---|
| `axum` | `0.8` (`http1`, `json`, `tokio`) | as the sibling services |
| `base64` | `0.22` | as ws-gateway / telemetry-svc |
| `form_urlencoded` | `1` | as sticky-svc / integrations-svc (FCM OAuth form body) |
| `metrics` | workspace | |
| `metrics-exporter-prometheus` | `0.16` | |
| `percent-encoding` | `2` | as integrations-svc (FCM project id path segment) |
| `reqwest` | workspace | FCM client and the auth-svc admins lookup |
| `ring` | `0.17` | RS256 signing of the FCM service-account JWT; also SHA-1 for the legacy v5 dedup ids; as ws-gateway |
| `serde_json` | workspace | |
| `sqlx` | workspace | |
| `thiserror` | workspace | |
| `tokio` | workspace, `signal` | |
| `tracing` | workspace | |
| `tracing-subscriber` | `0.3` (`env-filter`, `json`) | |
| `uuid` | `1` (`v4`, `v7`) | |
| dev: `http-body-util` `0.1`, `tower` `0.5` (`util`) | | declared as in integrations-svc; currently unused by the tests (declared so a router test can be added) |

Not used on purpose: `chrono`/`time` (D-C1 open), `serde` derive (JSON is read and written by hand to reproduce
Go `encoding/json`), `rsa` (ring signs instead), `regex`, `tower-http`.

### SHARED-CRATE-REQUESTS

1. **`bliss-outbox`: `OutboxTx::insert` has no `org_id`.** notification-svc's `outbox` has an `org_id` column
   (migration 003) that the org purge depends on, so this service inserts through its own SQL
   (`Repository::enqueue_outbox`). An `insert_with_org` (or an optional org argument) would let it use the shared
   crate. The shared claim/mark/quarantine statements are used unchanged through `bliss-outbox-worker`.
2. **`bliss-http-metrics::go`**: the legacy `path` label for an unmatched route is `other` and the `method` label is the raw
   method; `go::track` uses `unmatched` and a bounded method. Only dashboards that select on `path="other"` would notice.
   Optional: a parameter for the unmatched label.
3. **`bliss-auth` Go flavour (optional)**: legacy Go `jwtauth` accepts a token without `iat` and without `nbf`
   rules of PyJWT, and answers every token failure (including an unreachable JWKS) as 401 `invalid token`.
   This service maps `AuthFailure` onto that, but `bliss-auth` still *requires* `iat` and `sub` as PyJWT does
   (auth-svc always mints both, so real tokens are unaffected).
4. **`bliss-observability`**: if the lead wants Go `slog` log lines rather than `tracing-subscriber` JSON, this
   service should be switched to `Logger::slog` (not done; see QUESTIONS).

### NEW-CRATES-NEEDED

None.

### QUESTIONS

1. **Authz metric label.** Legacy `jwtauth` builds its guard with the service label `go-http`
   (`authzver.FromEnv("go-http")`), so notification-svc and messaging-svc share `authz_check_total{service="go-http"}`.
   This port keeps `go-http` (existing series/alerts group `by (service)`). Should it become `notification-svc`?
2. **Privileged database role.** `bliss-db` refuses a role with `SUPERUSER`/`BYPASSRLS` outside `TB_ENV=development`.
   The legacy had no such check and has no RLS policy. If production's `notification` role is privileged, the Rust
   service will not start until the role is changed (or the lead sets the policy to `Warn` in `db_config`).
3. **Metrics outermost vs the legacy order.** `bliss_http_metrics::go::instrument` is the last layer (brief rule),
   so CORS preflights and handler 500s are now counted; the legacy counted neither.
4. **Single outbox drainer.** The shared worker takes an advisory lock (`taskboard:notification:outbox-drain`), so only
   one replica drains; legacy replicas drained disjoint batches concurrently (`SKIP LOCKED`). Throughput per
   replica is unchanged; the extra replicas no longer add publish parallelism.
5. **Consumer failure handling.** Legacy stopped the process on any abandoned batch (`c.stop()`); this port
   seeks every partition back and retries in-process (the brief's pattern). Confirm.
6. **`GET` implies `HEAD` in axum**, chi answers 405 for `HEAD` on these routes.
