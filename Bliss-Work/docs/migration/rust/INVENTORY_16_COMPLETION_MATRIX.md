# Inventory completion matrix (16 entries)

STATUS DISCIPLINE: states used here are only `NOT_STARTED`, `AUDIT_IN_PROGRESS`, `IMPLEMENTATION_IN_PROGRESS`, `BLOCKED_BY_OWNER_DECISION`, `SOURCE_IMPLEMENTED_UNVALIDATED`, `SOURCE_COMPLETE_PENDING_REVIEW`, `RETAINED_NON_RUST_APPROVED`, `RETIRED_APPROVED`. Nothing here is `PARITY_VALIDATED`, `CI_VALIDATED` or `DEPLOYED`. **No Rust file written in the 2026-11-23 implementation phase was ever compiled, linted or executed.** Earlier evidence recorded in the older reports (unit/Postgres/differential runs for doc-converter, sticky-relay, sticky-svc and integrations-svc) predates this phase and does not cover the new source.

`SOURCE_IMPLEMENTED_UNVALIDATED` means: every legacy route/consumer/worker/job that is not listed under "Outstanding" has Rust source written to match the legacy behaviour. It does NOT mean it compiles or matches.

Programme state: **BLOCKED** (open owner decisions — see `OWNER_DECISIONS_REGISTER.md`; open validation — see `NEXT_VALIDATION_PLAN.md`). Not COMPLETE.

## Summary

| # | Entry | Legacy | State | Blocked by owner decision | Outstanding functionality (short) |
|---|---|---|---|---|---|
| 1 | auth-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | D-06 (default 120/min bucket), D-04, D-07 confirm, BW2-03, JWT `aud` | `GET /auth/captcha` image (no raster/font crate in the lock); slug transliteration (`deunicode`) |
| 2 | billing-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | **D-01** (isolation layer policy not implemented) | RLS/role/`org_id` changes, rate limiting, signed internal assertion — all deliberately not added |
| 3 | doc-converter | Python | SOURCE_COMPLETE_PENDING_REVIEW | — | no behavioural gap found; zip-parser acceptance corpus to build |
| 4 | email-worker | Python | SOURCE_IMPLEMENTED_UNVALIDATED | **D-02a** | SMTP transport needs the `lettre` crate (binary refuses to start without it); template goldens |
| 5 | graph-gw | Node/TS | RETAINED_NON_RUST_APPROVED (with caveat) | — | none; no signed approval record located, see disposition |
| 6 | integrations-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | **D-I1..D-I10** (defaults unchanged), D-I6 KMS refusal | OpenAPI routes, OTel crates, KMS provider |
| 7 | messaging-svc | Go | SOURCE_IMPLEMENTED_UNVALIDATED (with listed 501/refused items) | **BW2-03**, D-T1 (recurring meetings) | recurring meetings + series edit/top-up (501 until a time-zone resolver, D-T1); recordings and S3 media refused at boot (no crate); fleet-wide limiter, lag gauge, tracing |
| 8 | notification-svc | Go | SOURCE_IMPLEMENTED_UNVALIDATED | **D-02b** | OTel, recoverer, `ReadHeaderTimeout`; Go reference UUIDv5 vector |
| 9 | region-bridge | Go | BLOCKED_BY_OWNER_DECISION | **region-bridge migrate-or-retire** | whole entry (analysis done; no Rust code by design) |
| 10 | sticky-relay | Go | SOURCE_COMPLETE_PENDING_REVIEW | — | rerun parity on current rdkafka crate; ACL check for idempotent producer |
| 11 | sticky-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | D-06 | OTel; `/docs/oauth2-redirect`; legacy `auth.py` version question |
| 12 | task-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | **D-T1** (deadline rules 501), D-06, D-C1 | `resolve_deadline` for RELATIVE+DAYS and FIXED_TIME; time-zone library |
| 13 | telemetry-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | D-06, D-C1/D-T1 (non-UTC rollup zone) | desktop sampler / ingest-token / OTLP-logs are ABSENT in the legacy tree (nothing to port); OTel |
| 14 | ws-gateway | Go | SOURCE_IMPLEMENTED_UNVALIDATED | — | Redis Cluster client, HTTP server timeouts, OTel, panic recoverer |
| 15 | delivery-svc | Go | SOURCE_IMPLEMENTED_UNVALIDATED (independent audit done) | — | 7 audit findings open/accepted (`ws-gateway/REQUESTS.md`) |
| 16 | outbox-redrive | Go | SOURCE_IMPLEMENTED_UNVALIDATED (independent audit done) | — | as 15 |

---
Per-entry detail. Common facts: all Rust source lives in `Bliss-Work/rust-services/` of the working copy `/home/blisswork/work/rust-migration-wc` and has NOT been merged to the production repo tree; "files changed" counts are new/changed files against the frozen snapshot's `SHA256SUMS.txt` (full list: `UNVALIDATED_SOURCE_CHANGES.md`).

## 1 auth-svc
* **Legacy inspected:** `services/auth-svc/app/**` (routes, admin, routing, billing/AEIV, jobs), migrations. **Rust:** `rust-services/auth-svc/` (new lib+bin; the earlier fragment held only `tokens.rs`). Doc: `auth-svc-migration.md`.
* **Routes:** `/.well-known/jwks.json`, `/healthz`, `/readyz`, `/metrics`; `/auth/*` login/refresh/logout/sessions/me/directory/users/orgs (create, switch, mine)/members/invites (create, list, revoke, verify, accept, batch, import-parse)/ownership/org lifecycle/MFA (TOTP, backup codes, step-up)/password reset/email verify/billing (`status`, `handover`, `refresh`, AEIV webhook)/super-admin login+me/support; `/internal/*` (user lookup, audit verify, DEK rotate, reproject, org admins, outbox-events pull, file/setting audit events, exemptions check); `/admin/v1/*` (audit, exemptions, ~35 read-model routes, alerts engine, integrations, settings, CSV exports).
* **DB:** legacy migrations as-is via `bliss-db`; `audit_append()` is the only audit write path; separate read-only pools for telemetrydb/billingdb/audit-archive (`adminsrc.rs`, service-local `sqlx::PgPool`; question to owner whether `bliss-db` should provide them).
* **Kafka/Redis:** produces `auth.events` (outbox poller, lock `taskboard:auth:outbox-drain`, secret stripping, murmur2) and `routing.events.v1`; consumes `routing.events.v1` (group `auth-routing-<SITE_ID>`, only when a peer is configured). Redis: `authz:*`, `orgsusp:*`, pub/sub `authz:changed`/`orgsusp:changed`, `authrl:*` sensitive limiter (bucket-compatible), default limiter own keys.
* **Authn/z:** EdDSA minting + JWKS rotation; own-route verification re-composed from `bliss-auth`/`bliss-authz` (`RearmOnReject`); internal token routes; SuperAdmin gate.
* **Workers/jobs:** outbox poller, authz reconcile (20 s), routing consumer/capacity reporter, billing scheduler/`billing-sync`, CLIs `purge-orgs`, `audit-reconcile`, `prune-refresh-tokens`, `prune-event-tables`, `redact-expired-secrets`, `expire-pending-secrets-once`, `warn-expiring-org-deletions`, audit-archive exporter.
* **Observability:** `bliss_http_metrics::instrument` outermost, `authz_check_total`.
* **Known differences:** `EmailStr` text approximate; slugs ASCII-only; 422 bodies carry only `type,loc,msg`; HEAD on GET served (FastAPI 405); >1 MiB without Content-Length cut by axum; routing event with unparsable `occurredAt` counted `rejected_by_db`; hand-written multipart/CSV readers; capacity alerts logged only (ops webhook/email not ported); `list_users` decrypt — legacy appears to misuse its cryptor, implemented the evident intent (question).
* **Outstanding:** captcha image; compile; tests (only pure-logic unit tests exist); parity diff; SQL validation against real schemas.
* **Owner decisions:** D-06, D-04, D-07, BW2-03, JWT `aud`, D-C1 (moot here).
* **Files:** 55 new + 2 changed under `auth-svc/` (about 17,000 lines). **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

## 2 billing-svc
* **Legacy inspected:** `services/billing-svc/app/**`, 10 migrations. **Rust:** `rust-services/billing-svc/` (~8,500 new lines, ~33 modules; `config.rs`, `dec.rs`, `timeutil.rs` pre-existing). Doc: `billing-svc-migration.md`.
* **Routes:** all 24 (3 operational, 3 balance/ledger, 4 packages/pricing, 5 purchases, 3 donations, Razorpay webhook, 3 internal `/internal/v1/billing/*` with per-callee `X-Internal-Token`), legacy 404/405 `{"detail"}`, CORS, 1 MiB body, request id.
* **DB:** all SQL in `src/store/` behind `Store::begin(Scope::Org|System)`; no RLS/schema change (D-01). Order locks via `pg_try_advisory_xact_lock` on a held `Tx` (same key space as legacy session locks).
* **Kafka/Redis:** produces `billing.events.v1`, `billing.pricing_changed.v1` (outbox worker, lock `taskboard:billing:outbox-drain`, murmur2); Redis only via the authz guard (`RearmOnReject`). Outbound auth-svc `/internal/v1/admin/exemptions/check` (fail-open, 2 s).
* **Authn/z:** JWT via `bliss-auth`; internal token; Razorpay HMAC (webhook, checkout).
* **Workers/jobs:** outbox worker; `run-renewals`, `run-reconciliation`, `healthcheck` subcommands (no production unit existed in legacy).
* **Known differences:** non-UUID `org_id` in JWT → 500 on every JWT route; approximated `json_invalid`/datetime messages; added RED metrics (legacy had none); no `/docs`/redirect; `Db::connect` refuses a superuser role outside development (billing STAGING compose uses the bootstrap superuser); `Dec` is i128-based, not Python's 28-digit context.
* **Outstanding:** D-01-dependent changes only (RLS, `org_id` columns, system-scope policy, role split, rate limiting, signed assertion); compile/tests/differential with mock Razorpay/FX.
* **Owner decisions:** **D-01**. **Status: SOURCE_IMPLEMENTED_UNVALIDATED** (the isolation layer is exactly as legacy — application predicates — pending D-01).

## 3 doc-converter
* Legacy `services/doc-converter` (Python) vs `rust-services/doc-converter`. Read-only gap audit (`doc-converter-sticky-relay-gap-audit.md`): no behavioural code gap. No source edited this phase.
* **Outstanding:** zip-parser differential corpus (`zipfile` vs `zip` crate acceptance); historical isolated-environment evidence (62 scenarios, sandbox 18/18) predates this phase and is not re-run.
* **Status: SOURCE_COMPLETE_PENDING_REVIEW.** No owner decision.

## 4 email-worker
* **Legacy inspected:** `services/email-worker` (pure Kafka consumer; no HTTP). **Rust:** `rust-services/email-worker/` (new, 31 files). Doc: `email-worker-migration.md`.
* **Consumers:** invite worker (`auth.events`, group `email-worker`, earliest) and relay consumer (`messaging.events.v1` + `task.events.v1`, group `email-worker-relay`, latest) — claim in `email_consumed`, 3-state claim, reaper, `mail_transport` with `covered_envelopes`, DLQ `email-worker-dlq` (3 failures / 1 for SMTP 5xx), secrets fetched from auth-svc `/internal/outbox-events/{id}`.
* **DB:** every statement ported unchanged (`pg_store.rs`); no RLS/org column (D-02a); each runs in `begin_system(CrossOrgWorker)`.
* **Redis:** `presence:u:<id>` zset read with `ZRANGEBYSCORE` (70 s window).
* **Observability:** stuck-consumer gauges (served only if `METRICS_PORT` set); file heartbeats + `healthcheck` subcommand.
* **Known differences:** tracing JSON vs structlog; time formatting via PostgreSQL; DLQ key = event id; 250 ms linger; privileged-role refusal outside development. Legacy flaws kept and flagged: DLQ deny-list leaks email, non-UUID `eventId` wedges the partition, swallowed DLQ failure advances offset.
* **Outstanding:** `lettre` crate (needs dev-host lock regeneration) — until then the binary refuses to start; Jinja template golden diff; OTel.
* **Owner decisions:** **D-02a**. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

## 5 graph-gw
* Retained as Node/TypeScript. `graph-gw-retained-disposition.md`: **RETAINED_NON_RUST_APPROVED** with the caveat that no signed approval record was found (the status is taken from `graphql_gateway_disposition.md` and the earlier tracker); upstream interfaces it consumes from auth-svc (`GET /auth/users`) and messaging-svc (`GET /api/v1/inbox/peers`) are preserved by the Rust ports (messaging `inbox/peers` keys pinned by a unit test). No Rust work.

## 6 integrations-svc
* **Legacy inspected:** whole service. **Rust:** `rust-services/integrations-svc/` (earlier work + this phase: 4 new, 8 changed files). Doc `integrations-svc-migration.md`, `decisions/D-I-integrations.md`.
* **Fixed this phase (source):** `DATA_KEK_VERSION` / `DATA_DEK_CACHE_TTL_SECONDS` ignored → read; `db_pool_*` gauges never started → `spawn_pool_gauges`; structlog JSON log format; Kafka `traceparent` only when `OTEL_EXPORTER_OTLP_ENDPOINT` set; trailing-slash 307; limiter skips unmatched routes; refresh `expires_in` strictness; murmur2 outbox partitioner.
* **D-I1..D-I10:** records written; alternatives for D-I1, D-I2, D-I7, D-I9 are compile-time constants all `false` (`legacy_exact.rs`, `workers::ORG_CONSUMER_LEGACY_OFFSET_RESET`) so defaults unchanged; D-I3/4/5/6/8/10 have no switch; D-I6 (KMS) is a hard startup refusal.
* **Outstanding:** `/docs`, `/redoc`, `/openapi.json` (404), OTel crates, KMS provider, real-provider sandboxes (earlier differential used MOCK providers). **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

## 7 messaging-svc
* **Legacy inspected:** Go `services/messaging-svc` (routes, internal routes, consumers, workers, CLIs, migrations). **Rust:** `rust-services/messaging-svc/` (new: 66 files, ~26,000 lines, five binaries: service, `prune-event-tables`, `gc-attachments`, `redrive-dead-letters`, `backfill-threads`). Doc `messaging-svc-migration.md` (route tables, workers, differences, remaining list, uncompiled-file list).
* **Routes implemented (source):** DMs (send/open/self/reply/ignore/list/messages/read/clear/hide/dismiss/delete/bulk delete/reactions/stars/unread-counts/block/unblock), threads and task chat, channels (create/list/open/mine/messages/members/join/leave/rename/delete/clear/read/roles/kick/blocks/receipts/seen-by/pins/stars/reactions/bulk delete/starred), star history, inbox + `inbox/peers` (graph-gw contract, keys pinned by a unit test) + item actions, mail (drafts, send, inbound, read state, attachments) and `/internal/mail/*`, attachments/media (signed links, MIME sniffing, ranges, hand-written multipart reader), Office previews (doc-converter client), maps proxy, forwards, calls (model/reads, signalling writes, lifecycle events, invites, join-by-link, ad-hoc conference, 30 s call sweeper, 2 s ring sweeper, LiveKit token/telemetry/webhook, call chat and notes, one-off meetings, series read/cancel/edit), internal routes (`delivered`, `hydrate`, `calls/blocked`, `calls/stints`, `channels` x3, `keys/rotate`).
* **DB:** legacy migrations as-is; org-scoped data via `bliss-db` tenant scope; forced deviation — Go widens one transaction to `app.bypass_rls` (rosters, end-call, clear-lobby, series cancel/update/top-up); `bliss_db::Tx` cannot, so these run in a second system-scope transaction with explicit org/creator checks (shared-crate request 7; the two reads are not one snapshot).
* **Kafka/Redis:** produces `messaging.events.v1` (outbox poller: LISTEN `outbox_wake` + 500 ms poll, `SKIP LOCKED`, ack before mark; FNV partitioner as Go), consumes `auth.events` (user lifecycle, `org.deleted` purge of 28 tables + blobs) and `task.events.v1` (group `messaging-svc-inbox-tasks`, dead-letters after 8 attempts, encrypted payloads). Redis: `mc:up:{org}:{user}` name cache only; fleet-wide `rl:*` limiter NOT ported (per-pod in-process limits).
* **Authn/z:** Go-compatible verifier on `bliss-auth` (`ProbeAfterWindow`, `go-http` label, Go bearer failure bodies, temporary `authdiag` logs kept, never the token); `crypto_boundary.rs` uses `bliss-crypto` unchanged. **Not promoted:** BW2-03 evidence (kid-less tokens, algorithm set, `exp:0`; Go↔Rust↔Python crypto corpus; `org_keys` advisory-lock hash `hashtext` vs Go `hashtextextended` in a mixed fleet) is not produced.
* **Known differences:** Go envelope and chi plain 404/405; ids lowercased; reads decrypt in-transaction; uploads and previews buffered in memory; reduced MIME signature table; no `Last-Modified`; `GET /mail/{id}` uncached; bad `GET /inbox` cursor is 500 (as Go); `backfill-threads` ported encryption-aware (Go tool predates column encryption) — owner question whether to retire it.
* **Outstanding:** recurring meetings / series edit / series top-up (501 behind `TimeZoneResolver`, D-T1; Go's recurrence is zone-dependent so task-svc's UTC-only approach cannot be reused); recordings (`RECORDINGS_ENABLED` fails boot) and `MEDIA_BACKEND=s3` (no crates); fleet limiter, `messaging_consumer_lag` gauge, tracing; PostgreSQL tests (none exist), compile, differential.
* **Owner decisions:** BW2-03, D-T1/D-C1. **Status: SOURCE_IMPLEMENTED_UNVALIDATED** (messaging cutover remains blocked by BW2-03 sign-off).

## 8 notification-svc
* **Legacy inspected:** Go `services/notification-svc` (migrations in `internal/db/migrations`). **Rust:** `rust-services/notification-svc/` (new, 22 files). Doc `notification-svc-migration.md`.
* **Routes (11):** healthz, readyz, metrics, 6 notification routes (bare array + paged/base64url cursor), 2 device routes. Go error envelope `{"error":{code,message,requestId}}`, Go plain bearer errors, HTML-escaped output with trailing newline. **No internal routes and no rate limiter in legacy; none added.**
* **Kafka:** consumes `task.events.v1`, `auth.events`, `messaging.events.v1`, `billing.events.v1` (group `notification-svc`, latest, batches 200 / 25 ms, DLQ `notification.events.v1.dlq`, savepoint isolation, seek-back); outbox → `notification.events.v1` keyed by recipient (FNV default partitioner); `org.deleted` purge.
* **Other:** FCM HTTP v1 (reqwest + ring RS256), 4 workers, retry once, deletes unregistered tokens; `prune-event-tables`; `healthcheck`.
* **DB/D-02b:** no RLS; recipient sees notifications across orgs; `device_tokens` upsert reassigns across users — ported as legacy behind `repo.rs`/`access.rs`; HTTP routes use tenant scope, consumer/purge/outbox use system scope.
* **Known differences:** failed batch retried in-process (legacy stopped the process); one drainer (advisory lock) vs concurrent `SKIP LOCKED`; unmatched routes labelled `unmatched`; `bliss-auth` also requires `iat`/`sub`; `go-http` metric label kept.
* **Outstanding:** OTel, panic recoverer, `ReadHeaderTimeout`; Go reference vectors for UUIDv5 dedup ids; real FCM/Kafka tests. **Owner decisions:** **D-02b**. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

## 9 region-bridge
* **Legacy inspected:** all Go (2,767 lines). **Rust:** none (by design). Docs: `region-bridge-migration.md`, `decisions/region-bridge-disposition.md`.
* **Evidence (repository only):** not in `docker-compose.prod.yml` (never, per git history); opt-in overlay; gateway compose file absent; example env commented out; prod routing consumer dormant; a prior `docker ps` audit found no container; only `routing.events.v1` / `region-bridge-dlq` topics exist in prod Kafka. The repository cannot prove the negative for other hosts.
* **Recommendation:** verify read-only (containers, `BRIDGE_PEER_REGIONS`/`SITE_ENDPOINT_MAP`, consumer-group offsets, topic traffic, firewall 7222, product intent) → retire if no use, migrate if an active mesh exists (needs a NATS JetStream client not in the lock and a two-cluster acceptance environment). Go stays as the reference and rollback.
* **Status: BLOCKED_BY_OWNER_DECISION.** Nothing may be ported or retired until the owner decides.

## 10 sticky-relay
* Read-only audit: no behavioural gap; no source edited. **Outstanding verification:** the earlier parity evidence does not record which Kafka client was used, so rerun it against the current rdkafka-based crate; confirm the production ACL permits `IDEMPOTENT_WRITE` (idempotent producer is new vs kafka-go). Producer stays on the FNV `Hash` partitioner (legacy kafka-go). **Status: SOURCE_COMPLETE_PENDING_REVIEW.**

## 11 sticky-svc
* **Fixed this phase (source):** request/response size summaries (service-local `http_size.rs`, shared wiring spec in REQUESTS.md); **invalid W3C `traceparent` bug** (u128 span id formatted `{:016x}`) → env-gated, valid `trace.rs`; `/docs`/`/redoc`/`/openapi.json` outside production (hand-written, never diffed against FastAPI); 405 `Allow`, trailing-slash 307, CORS preflight/`Vary: Origin`, 413 body drain, limiter skips unmatched routes, `includeUnpinned` t/y/f/n; consumer edge cases (`org.deleted` unparsable id, Python truthiness for ids, `statusVersion` int4); config aggregation, pydantic empty-string semantics, structlog logs; murmur2 outbox partitioner.
* **Outstanding:** OTel, `/docs/oauth2-redirect`; which legacy `auth.py` the Rust must match for invalid UUID claims (working copy lacks the UUID validation present in the production checkout's uncommitted change). **Owner decisions:** D-06. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

## 12 task-svc
* **Fixed/added this phase (source):** HTTP middleware stack (request id, security headers, body cap, CORS, JSON 404/405, rate limit); double bearer verification (double-counted `authz_check_total`) removed via `CachedAuth`; **outbox partitioner → murmur2**; production config validators; `/readyz` 3 s bound; consumer reconnect backoff; empty-username fallback; `py_strip`; `prune-event-tables`; the four analytics routes (`analytics.rs`), export (`export.rs`, 5000 rows), SCHEDULED/RECURRING creation (`deferred.rs`), schedule worker (`schedule_worker.rs`), `calendar.rs` (only Rust-side calendar maths; UTC-aware, D-C1 governs it).
* **D-T1 effect, exactly:** `POST /tasks` with any `recurrence.deadline` answers 501 after other validation; worker occurrences needing `resolve_deadline` (RELATIVE+DAYS, FIXED_TIME) roll back and are parked/retried every 60 s — nothing is created with a wrong deadline. Everything else (SCHEDULED, no-deadline series, RELATIVE minutes/hours) is served. Unblock = one `impl TimeZoneResolver` + one line in `main.rs`. (Correction to the D-T1 packet: recurrence maths is not zone-dependent in legacy.)
* **Outstanding:** D-T1 resolver, PostgreSQL tests for the schedule worker and analytics handlers, unverified fingerprint serialization of `scheduledFor`/`deadlineAt`, invalid-UUID `channel_id` 404 vs legacy forward. **Owner decisions:** D-T1, D-06, D-C1. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

## 13 telemetry-svc
* **Fixed/added (source):** whole HTTP envelope (`http_layer.rs`: CORS, six security headers, request id, 1 MiB cap, principal pre-verification, default limit, JSON 404/405); **startup bug** (`meeting_sync_state` wrongly required FORCE RLS → service would refuse to start); `/readyz` envelope; `/telemetry/intervals` pydantic-shaped validation (`interval_wire.rs`); rate limits at legacy numbers/scopes (`ratelimit.rs`, 600 default, beacon 120, intervals 60, export 10); env-gated tracing helpers (`trace.rs`).
* **Desktop sampler / ingest-token / OTLP-logs:** the legacy tree has only 12 routes; `ingest_tokens` appears only as DDL/RLS/purge; modules referenced by `otel-collector.yaml` and tests (`routes/agent.py`, `otlp_bridge`, `otlp_logs`, `sessionizer`) **do not exist** and the tests skip via `importorskip`. Nothing was invented. Question to owner: is the production image built from another source?
* **Known differences:** org purge omits `meeting_stints`, `activity_devices`, `activity_ingest_counters` (legacy gap copied); HEAD on GET answered; no `/docs`; panics not turned into 500 envelope; pydantic JSON/datetime/UUID message approximations.
* **Outstanding:** OTel crates; non-UTC `ROLLUP_TIMEZONE` (D-T1); tests driving the assembled middleware. **Owner decisions:** D-06, D-C1/D-T1. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

## 14 ws-gateway
* **Closed this phase (source):** replay Redis-read failure semantics; `normalizeAddr`; request-id/security-headers/CORS middleware in Go order; `/healthz` with `IMAGE_TAG`, `/readyz` 3 s Redis ping; Redis TLS options (`bliss_redis::TlsOptions`, **unverified redis-rs API**); refuse a multi-node Redis URL at startup.
* **Open (documented in `ws-gateway-migration.md`):** Redis Cluster client (`bliss-redis` is single node), HTTP server timeouts, OpenTelemetry, panic recoverer. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

## 15 delivery-svc and 16 outbox-redrive
* Independent audit against the Go source: **27 findings, 20 fixed in source, 7 open/accepted** (`delivery-svc-audit.md`). Major fixes: no tracing subscriber installed (all error logs were discarded); redrive wrote empty outbox entries for invalid base64 (data-integrity); broadcast consumer never reconnected after a Kafka read error; probable compile break (`Arc<RawValue>` needs serde `rc`); outbox bytes differed from Go (compaction/key sort/HTML escaping) which would duplicate entries in a dual run; `-apply` flag form rejected; mistyped `-topic` exited 0; invented `REDIS_CLUSTER_URLS` switch; startup topic check too strict; stuck-consumer signal refresh. Open: group eviction after >5 min Redis outage (needs a `bliss-kafka` consumer option), narrower refusal rule (only WRONGTYPE), OTel/HTTP timeouts/Go runtime metrics, accepted JSON-case differences; 8 MiB / 50,000-recipient push cap inherited.
* **Status: SOURCE_IMPLEMENTED_UNVALIDATED** (both).
