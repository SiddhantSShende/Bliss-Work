# LEGACY_TO_RUST_PARITY_REPORT

Behavioural comparison of each Rust entry against its legacy implementation, dimension by dimension (API, business logic, database/RLS, Kafka, Redis, workers/jobs, external integrations, observability). Verdict vocabulary: MATCH = read-equivalent in source; PARTIAL; GAP; NOT_VERIFIED = needs a run. **No verdict here means "behaves identically at runtime"** — no differential run exists for the current source of 11 of the 14 Rust-bound entries.

Lead summary of the largest semantic gaps: auth `GET /auth/captcha`; email-worker SMTP; messaging series/recordings/S3 and fleet limiter; task `recurrence.deadline`; integrations/task KMS; ws-gateway lifecycle and cluster; billing RLS (D-01); runner semantics (`app.bypass_rls`, changed-migration re-run); outbox byte serialisation; null-key handling; per-publish metadata fetch.

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---

## Entry 1 — auth-svc

### Parity table

| Area | Verdict | Reason (path:line) |
|---|---|---|
| API / routes | PARTIAL | 107/108; `GET /auth/captcha` absent (`routes/mod.rs`; `captcha.rs:9`). Middleware order matches legacy (`middleware.rs:44-55` vs `main.py:144-181`). |
| Business logic | NOT_VERIFIED (read-parity high) | login/refresh/reuse/lockout/MFA/audit/purge/billing re-read against legacy and match (see Claim verification); nothing executed. |
| Database / RLS | PARTIAL | RLS GUC discipline preserved via `dbx::begin_*`; startup `require_forced_rls` is new and all 8 listed tables are FORCE-RLS in migrations (0003, 0005, 0032). Migration runner omits legacy bypass-prepend (F-auth-05). |
| Kafka | PARTIAL / NOT_VERIFIED | `auth.events`/`routing.events.v1` producer: murmur2 partitioner, `acks=all`, idempotent (`events.rs:149-155`, `bliss-kafka/producer.rs:60-66`); consumer group `auth-routing-<SITE_ID>`, earliest, manual commit. Blocking metadata fetch per publish (F-auth-07). No traceparent headers (legacy `inject_headers`). rdkafka vs legacy aiokafka client (D-10 ADR deviation, memory note). |
| Redis | MATCH (source) | `authz:v:`, `orgsusp:`, `authz:ready`, `authz:changed`, `orgsusp:changed` identical (`bliss-authz/src/lib.rs:42-46` vs `shared/authz_version/authz_version.py:58-62`); TTLs 2h/10min/90s, 20 s loop, 15 min window, 30 s overlap, Lua text identical (`authz_publish.rs:41-46`, `redisx.rs:23-34`). `authrl:<METHOD>:<path>:<ip>` identical (`ratelimit.rs:98`). Default limiter not compatible (D-06). `captcha:<id>` hash + Lua identical. |
| Workers / jobs | MATCH (source) | 5 loops + 7 CLIs ported; invocation mechanism not wired into ops (F-auth-03). |
| External integrations | PARTIAL | AEIV client/webhook, doc-converter, Prometheus/Alertmanager, telemetry/billing read pools, audit-archive DB all ported in source; none executed. Capacity ops-alert webhook only when URL set (as legacy). |
| Observability / OTel | PARTIAL | `bliss_http_metrics::instrument` + app counters named as legacy (`authz_publish_failures_total`, `audit_archive_*`, `outbox_dead_lettered_total`); OTel tracing not ported (`auth-svc-migration.md` D-I8), no trace headers on Kafka. |

### Claim verification
- CAPTCHA image generation — **NOT-FOUND / CONTRADICTS "route list complete"**: not produced, not a 501; route unregistered (`routes/mod.rs`, `captcha.rs:9-10`, `lib.rs:28`). Doc is honest about it (`auth-svc-migration.md` BLOCKED row); matrix lists it as "outstanding".
- Routes list completeness — **VERIFIED-IN-SOURCE (107/108)**: scripted diff of 108 legacy decorators vs 108 Rust registrations; only `GET /auth/captcha` missing; `GET /metrics` added (legacy Instrumentator).
- Admin/internal routes — **VERIFIED-IN-SOURCE**: 40 `/admin/v1/*` + 9 `/internal/*` present with real bodies (`routes/admin.rs`, `admin_reads.rs`, `internal.rs`, `exemptions.rs:156`). Admin read models written from legacy SQL, never diffed (doc remaining #2).
- Outbox poller + partitioner — **VERIFIED-IN-SOURCE (with an unverifiable premise)**: legacy producer = `AIOKafkaProducer(enable_idempotence=True, acks="all")` with NO custom partitioner (`shared/kafka_lazy_producer/kafka_lazy_producer.py:55-65`; grep `partitioner` in auth-svc/shared = none), i.e. aiokafka's default (murmur2, Java-compatible; aiokafka not installed on this host so NOT VERIFIED from library source). Rust: `Partitioner::Murmur2` for every topic (`events.rs:155`), implementation `bliss-kafka/partitioner.rs:44-80` with 5 Kafka reference vectors and 2 "aiokafka" UUID vectors whose provenance is an out-of-repo Python port (`UNVALIDATED_SOURCE_CHANGES.md:29`). `routing.events.v1` and `auth.events` go through the same single poller/producer path, both keyed (`routing.rs:268,275,295` site/org/invite key; `routing_workers.rs:231` `SITE_ID`). Lock key `taskboard:auth:outbox-drain`, batch 100, 500 ms, backoff cap 60 s, oversize 1 MiB, 600 attempts all = legacy (`events.rs:36-47`). Divergence: Rust uses `bliss_outbox::OutboxTx` claim `ORDER BY created_at, id` (adds `id` tiebreak). Never run.
- authz Redis keys/channels — **VERIFIED-IN-SOURCE** (table above); `orgsusp:*` flag sync, stale scan/DEL/PUBLISH, sentinel-after-complete-pass, 503 `AUTHZ_PROPAGATION_PENDING` + `Retry-After: 5` (`middleware.rs:310-330`) all match `authz_publish.py`. Minor: Rust releases the publisher mutex between publish and org sync in `reconcile` (`authz_publish.rs:226-233`) where legacy holds `_lock` throughout (watermark can only move conservatively).
- Workers/CLIs — **VERIFIED-IN-SOURCE**: purge-orgs (`jobs.rs:166-269`, per-org transaction, same 8 statements, tombstone, shred-first, `org.deleted`), audit-reconcile + exporter (`archive.rs`, exit 0/1/2, metrics names), prune-refresh-tokens/prune-event-tables/redact/expire-once (`jobs.rs:30-152`, constants 10 000/24 h/500/7 d), billing scheduler tick + billing-sync (`aeiv.rs:717-870`, hold-back-on-AEIV-failure rule). Differences: `cryptor().purge_org` DEK-cache drop omitted (no effect in a separate CLI process, same as legacy `python -m`).
- JWKS/EdDSA minting + rotation — **VERIFIED-IN-SOURCE**: claim order, header `{"alg","kid","typ"}`, `memberships` <=24, `sid`, `av` int, no `aud`, `super_admin` guard (`keys.rs:16-251` = `security/keys.py:100-180`); JWKS lists current + previous kid (`JWT_PUBLIC_KEY_PATH_PREVIOUS`/`JWT_KID_PREVIOUS`) only when kids differ (`keys.rs`, `config.rs`). No rotation endpoint exists in either (`/internal/keys/rotate/{org}` is org-DEK rotation, not JWT keys).
- Session / refresh reuse detection — **VERIFIED-IN-SOURCE** (security notes).
- MFA/TOTP — **VERIFIED-IN-SOURCE** (security notes).
- Password hashing — **VERIFIED-IN-SOURCE** on parameters; unbounded concurrency (F-auth-06).
- `audit_append` — **VERIFIED-IN-SOURCE** (security notes). D-04 (whether prod roles were provisioned) is not determinable from source.
- Separate read-only pools — **VERIFIED-IN-SOURCE**: `adminsrc.rs:1-27,86-100` two lazy `sqlx::PgPool` (telemetrydb, billingdb) 4 connections, 1800 s lifetime, `statement_timeout=30000`, `SET TRANSACTION READ ONLY` per use (app-level only, as legacy), telemetry sets `app.bypass_rls`; `archive.rs:84-86` third pool (2 conns) with its own URL. All outside `bliss-db`, so they bypass bliss-db's privileged-role refusal and metrics. sslmode mapping (`normalize_sslmode`) is a behavioural approximation of the Python SSL context (doc says unverified).
- Rate-limiter bucket compatibility (D-06) — **VERIFIED for sensitive limiter, CONTRADICTED for default limiter** (F-auth-09).
- JWT `aud` — **VERIFIED-IN-SOURCE** (security notes).
- Duplicate bearer-token verification — **VERIFIED: none on the success path; two residual duplicates inherited from legacy** (security notes).
- Doc claims contradicted by source: "~14 000 lines" vs 16,987 (cosmetic); stale "not ported yet" headers (F-auth-11); "413 either way" (F-auth-08); "static lock check clean" vs F-auth-02.


## Entry 2 — billing-svc

### Parity table
| Area | Verdict | Reason |
|---|---|---|
| API/routes | MATCH (source) | all 24 present; auth deps per route match legacy (`balance.py:18,26,62`; `purchases.py:47,72,172`; `pricing.py:36,46`; `packages.py:29,45,65,95`; Rust `routes/*.rs` `auth::principal/org_admin/platform_operator`). One routing nuance: `GET /purchases/quote` is 405 in Rust (static route has POST only, `app.rs:57`); legacy Starlette falls through to `GET /purchases/{id}` with id=`quote` (no 405). NOT VERIFIED, reasoning from Starlette partial-match semantics |
| business logic | MATCH (source) / NOT_VERIFIED (behaviour) | quote math `pricing.rs` vs `pricing_quote.py:55-111`; settlement `settlement.rs:49-84` vs `purchase_settlement.py:101-124`; 3-phase order `orders.rs` vs `purchase_order_orchestration.py`; renewals `renewal.rs` vs `renewal.py`; reconciliation `reconciliation.rs` vs `reconciliation.py`. Same function inventory; no differential run |
| database/RLS | PARTIAL, by design | no RLS, no org predicates added (see Security). `Db::connect` Refuse policy is new (main.rs:63-72) |
| Kafka | MATCH (source) / NOT_VERIFIED | topics, lock key `taskboard:billing:outbox-drain` (`store/outbox.rs:19`, legacy `outbox_poller.py:140`), murmur2 partitioner (`main.rs:136`). Producer idempotence+`acks=all` vs aiokafka `acks=all` (kafka_lazy_producer.py:60) |
| Redis | MATCH | only the authz guard (`RearmOnReject`, `main.rs:104-108`) as legacy `guard_from_env("billing-svc")` (`auth.py:~38`) |
| workers/jobs | PARTIAL | CLIs ported; scheduling not wired (legacy had none for renewals; staging-only unit for reconciliation). Ops wrappers still call `python -m ...` (F-billing-03) |
| external integrations | MATCH (source) | Razorpay (`razorpay.rs`), FX (`fx.rs`), auth-svc exemptions fail-open 2 s (`exemptions.rs`) |
| observability/OTel | PARTIAL | legacy had no HTTP metrics and OTel only as Kafka `inject_headers()` in the poller; Rust adds RED metrics (`app.rs` `bliss_http_metrics::instrument`) and sends no trace headers (shared `KafkaPublisher::publish` has no headers param) |

### Claim verification
* Billing D-01: what exactly is implemented. VERIFIED-IN-SOURCE: app-level predicates only, identical to legacy; transaction-local `app.org_id` set (`bliss-db/src/tx.rs:64`) but read by nothing; `app.bypass_rls` set for system scope (`tx.rs:79`) but read by nothing; no RLS migration, `FORCE`, or `require_forced_rls` call (`main.rs:10`). Doc `D-01-billing-tenant-isolation.md` is consistent with this ("billing is NOT_STARTED" wording at its end is stale: the service is implemented).
* `Db::connect` refusing superuser outside development: VERIFIED-IN-SOURCE (`main.rs:66-69`, `bliss-db/src/pool.rs:85-95`). Billing staging compose uses bootstrap superuser: VERIFIED-IN-SOURCE (`docker-compose.billing-staging.yml:94,115`). Effect: Rust billing would refuse to start there.
* All 24 billing routes: VERIFIED-IN-SOURCE (table above; `app.rs:37-87`).
* Razorpay webhook HMAC: VERIFIED-IN-SOURCE (raw bytes, constant-time, fail-closed): `routes/webhook.rs:81-88`, `razorpay.rs:225-234` (`hmac_hex`, `constant_time_eq` at :60-76 region). Not executed.
* Internal-token routes: VERIFIED-IN-SOURCE (`routes/internal.rs:24-33`).
* Decimal: VERIFIED-IN-SOURCE that `Dec` is i128 coefficient + i32 exponent, no 28-digit context emulation (`dec.rs:1-18,26-30`); equivalence holds for bounded inputs (F-06).
* Advisory locks: VERIFIED-IN-SOURCE. Order locks `hashtext('purchase_order:{id}')` / `donation_order:{id}` as transaction locks (`store/mod.rs:130`); ledger debit lock `hashtext('credit-debit:{org}:{key}')` (`store/ledger.rs:51-58`) identical to `ledger.py:103-108`; migration lock `pg_advisory_xact_lock(hashtext($1)::bigint)` key `billing-svc:migrations` (`bliss-db/src/migrate.rs:69`, `main.rs:93`); outbox drain lock `taskboard:billing:outbox-drain`.
* Renewals/reconciliation, "no production unit existed in legacy": VERIFIED. Renewals: `app/jobs/run_renewals.py` docstring "not yet wired into infra/systemd", `infra/systemd` has no renewals unit, `scripts/` has no `run-billing-renewals.sh` (listing: only billing-sync.sh [auth-svc AEIV job], create-billing-db.sh, run-billing-reconciliation.sh). Reconciliation: staging-only timer/service (`infra/systemd/blisswork-billing-reconciliation-staging.*`) pointing at `docker-compose.billing-staging.yml`. Rust adds no scheduler (`jobs.rs:15`).
* Outbox + partitioner (murmur2 for Python producer): VERIFIED-IN-SOURCE. Legacy producer is `aiokafka==0.12.0` (`requirements.txt`) via `LazyKafkaProducer` with no explicit partitioner (`services/shared/kafka_lazy_producer/kafka_lazy_producer.py:60` sets only `acks="all"`), so aiokafka's default murmur2 partitioner applies. Rust `Partitioner::Murmur2` (`main.rs:136`), implementation `bliss-kafka/src/partitioner.rs:52-91` re-derived by me against Kafka's Java `Utils.murmur2` (seed 0x9747b28c, tail switch, `& 0x7fffffff`, modulo over partition count): matches by reading. Execution/vectors: DOC-ONLY (vectors "verified in an independent Python port").


## Entry 3 — Entry #3 doc-converter (Python, stdlib http.server)

### Parity table
| area | verdict | reason |
|---|---|---|
| API/routes | MATCH (evidence stale) | 62 scenarios incl. routing, kind selection, framing, magic confusion, hostile inputs; 59 identical + 3 pinned (malformed Content-Length rejected by hyper with 400: rules 032/035/991). Evidence 11-17. |
| business logic | MATCH (evidence stale) | prlimit/soffice argv identical (src/convert.rs:84-125 vs app/convert.py:19-37); CSV/JSON byte parity by 1,100+ vectors from CPython. |
| database/RLS | N/A | no database |
| Kafka / Redis | N/A | none |
| workers/jobs | N/A | none |
| external integrations | MATCH | LibreOffice only; no outbound network; same sandbox profile file (services/doc-converter/profile-template, one copy). |
| observability/OTel | MATCH | hand-rolled Prometheus text + JSON log line; no OTel in legacy either. |

### Claim verification
- Zip parser acceptance: DOC-ONLY for parity (no corpus); VERIFIED-IN-SOURCE for limits (src/validate.rs:55-78).
- Sandboxing/limits: VERIFIED-IN-SOURCE (src/convert.rs).
- SSRF/path traversal: VERIFIED-IN-SOURCE (no network code; fixed in-path name).
- Evidence: DOC + artifacts present (evidence/doc-converter/, 11-17); revision binding NOT PROVABLE.


## Entry 4 — email-worker

### Parity table
| Area | Verdict | Reason |
|---|---|---|
| API/routes | MATCH (n/a) | none in either |
| business logic | PARTIAL | decision logic ported, but cannot send mail: `mail.rs:214-233`. Templates are hand-composed (not Jinja): byte equality unverified (doc `email-worker-migration.md:137`) |
| database/RLS | MATCH (source) | same SQL (`pg_store.rs:84-111` vs `worker.py:709-729`), no RLS, global keys, D-02a open |
| Kafka | PARTIAL | 3-state claim, seek-back-on-failure (`kafka_loop.rs:84-95,120-135`), poison threshold (`worker.rs:516-536`, permanent SMTP 5xx -> 1) match legacy; async commit failures unobservable (`bliss-kafka/consumer.rs:149-151`); `recv_batch` error drops already-collected messages (relies on reconnect+uncommitted offsets) |
| Redis | MATCH, fail-open (`presence.rs:60-68`) | |
| workers/jobs | MATCH (source) | reaper deletes only `owner='relay'` pending rows older than `max(OFFLINE_THRESHOLD,180)` and never flips to `sent` (`relay.rs:24-26,281-299` vs `relay_consumer.py:1503-1538`) |
| external integrations | BLOCKED | SMTP missing; provider-mail path exists but process never starts |
| observability/OTel | GAP | `runtime.rs:16-17` "Not ported: OpenTelemetry spans (setup_tracing, Kafka traceparent extract/inject)"; DLQ sends no traceparent (`dlq.rs:20-21`). Heartbeat dir `/tmp/email-worker-health` and 180 s max age preserved (`health.rs:14-16`) |

### Claim verification
* `lettre` declared in Cargo.toml? NOT-FOUND (only a comment and an empty feature). Present in Cargo.lock? NOT-FOUND. Binary refuses to start? VERIFIED-IN-SOURCE (`mail.rs:228-232`, `runtime.rs:111`, `main.rs:21-24`). ANY working send path? NOT-FOUND (only feature-gated adapter that cannot compile and test fakes).
* SMTP implementation: VERIFIED-IN-SOURCE that a lettre adapter exists (`lettre_transport.rs`, 134 lines) and retry/classification logic around it exists (`mail.rs` MAX_ATTEMPTS 5, 0.5 s doubling to 8 s, permanent 5xx classification); unusable until the crate is added.
* Invite worker + relay consumer: VERIFIED-IN-SOURCE (above).
* DLQ (3 failures / 1 for SMTP 5xx): VERIFIED-IN-SOURCE (`worker.rs:~296-300,516-536`, legacy `worker.py:307,632`).
* Claim/reaper: VERIFIED-IN-SOURCE (`pg_store.rs:78-96`, `relay.rs:269-299`).
* Templates (Jinja -> Rust): VERIFIED-IN-SOURCE as hand-written placeholder substitution + Rust-composed control flow; byte equality NOT VERIFIED.
* D-02a: VERIFIED-IN-SOURCE as "implemented as legacy, global, no org column, no policy" (`pg_store.rs:1-17`).


## Entry 5 — graph-gw (Node/TypeScript, retained)

### Approval-record search (what exists, exactly)
| Source | What it says | Signed owner approval? |
|---|---|---|
| `docs/architecture/rust-target/graphql_gateway_disposition.md` (§2 "Decision: retain as Node/TS by default, not migrate in this wave"; present in $W and untracked in PROD at `PROD/docs/architecture/rust-target/`) | Agent-authored evaluation (Phase-1 audit citations, "AUDIT-VERIFIED"). Calls it a "Decision" but is an architecture recommendation. | NO |
| `docs/architecture/rust-target/architecture_decision_records.md:82-84` ADR-16 | `Status: PROPOSED`. Not ACCEPTED. (Contrast ADR-17 DEFERRED and ADR-18 DEFERRED, both explicitly "requires OWNER-DECISION".) | NO — status is PROPOSED |
| `docs/migration/rust/BLISSWORK_RUST_MIGRATION_MASTER_TRACKER.md:45` | "`graph-gw` is retained Node/TypeScript by current owner posture unless a later decision changes it." Unattributed, undated, no link to a message/record. Rows 26, 76, 99, 110 repeat it. | NO — assertion of a "posture", no record |
| `docs/migration/rust/graph-gw-retained-disposition.md:3-6` | Itself admits: "**No separately signed owner record exists in the repository**; if one is required, the owner should countersign this file." | NO (self-declared) |
| `docs/migration/rust/OWNER_DECISIONS_REGISTER.md:82` Q-GRAPHGW | "Provide the signed approval for retaining graph-gw as Node/TS (none located)". Status: open. | NO |
| `BLISSWORK_RUST_MIGRATION_STATUS.md:19,47` (work copy and PROD root) | "Retained / OUT OF MIGRATION ... documented as retain-by-default". | NO |
| Handoff snapshot `/home/blisswork/handoff/blisswork-rust-handoff-20261123T053325Z/04-COMPLETE-16-ENTRY-INVENTORY.md:17` | "Retained Node/TypeScript | none by decision". `02-FINAL-SOURCE-MANIFEST.md`/`05-EXCLUDED-FILES-REPORT.md` only list the file. | NO |
| `git -C PROD log -- Bliss-Work/services/graph-gw` | Only ordinary feature/dev commits (672a2ce1, 5719031d, fa24441e, d6a8c810, aca2fa2d, ...). No commit message about retention. `git log --all -S"graphql_gateway_disposition"` returns only "Agent host session ... baseline checkpoint" snapshot commits; `PROD/docs/architecture/rust-target/` and `docs/migration/` are **untracked** (`git status` `??`), so the disposition docs were never committed or reviewed. | NO |
| `graphql_gateway_disposition.md` anywhere else under /home/blisswork | Only $W and PROD copies (identical path); no duplicates with a signature. | NO |

**Conclusion:** retention is an *agent recommendation* (ADR-16 PROPOSED) plus an unsourced "owner posture" sentence. It is a safe default (no code change = no risk) but cannot be reported as an owner-approved decision. Impact if the owner disagrees: a Rust port of graph-gw would be needed (async-graphql not in `Cargo.lock`); today nothing depends on that choice.

### Upstream contract verification (Rust source only; NOT compiled/run)
graph-gw calls:
1. `GET {AUTH_BASE}/auth/users?ids=<csv>` (`services/graph-gw/src/loaders.ts:72-77`), chunked at `MAX_USER_LOOKUP_ROWS`=200 (`packages/shared/src/api/responseLimits.ts:15`), parses with `UserDTO` (`packages/shared/src/types/domain.ts:23-56`), rejects if >chunk rows or any `roles.length > 2` (`loaders.ts:78-91`). Relies on: forwarded `Authorization` bearer, org scoping (absent ids omitted), array response.
2. `GET {MESSAGING_BASE}/api/v1/inbox/peers[?kinds=A,B]` (`resolvers.ts:62-70`), parsed with `InboxPeerDTO` (`domain.ts:813-821`: `peerId uuid, username|null, displayName|null, lastEventAt string, unreadCount int>=0, itemCount int>=0`), cap `MAX_INBOX_PEERS`=500 (`responseLimits.ts:3`).

| Check | Rust evidence | Verdict |
|---|---|---|
| auth-svc route exists | `rust-services/auth-svc/src/routes/mod.rs:129` `.route("/auth/users", get(auth::users_by_ids))`; handler `routes/auth.rs:587-594` | VERIFIED-IN-SOURCE |
| `ids` parsing / cap | `routes/auth.rs:536` `MAX_BATCH_IDS=200` equals legacy `services/auth-svc/app/routes/directory_service.py:21`; csv split, trim, dedupe, UUID-check, 400 on empty/invalid/over-cap (`auth.rs:565-585`) | MATCH (static) |
| org isolation / omission of foreign ids | `service.rs:309-321` `WHERE u.org_id = $1 AND u.id = ANY(...) ORDER BY u.username` inside `dbx::begin_org_str` tx (`auth.rs:590`) | MATCH (static) |
| response keys graph-gw/zod reads | `service.rs:54-84` `UserDto` serde renames: `id, orgId, orgName, username, displayName, email, roles, emailVerified, status, plan, avatarUrl, mfaEnrolled, orgRequireMfaForAdmins, orgMfaGracePeriodEndsAt, themePrefs, customTheme, customThemeRevision` ⊇ every key `UserDTO` requires (`id, orgId, username, displayName, email, roles` + defaults) | MATCH (static) — `emailVerified` always bool (legacy optional; zod accepts) |
| messaging route exists | `messaging-svc/src/app.rs:145` `.route("/inbox/peers", get(api::list_inbox_peers))`, nested under `/api/v1` (`app.rs:279`) behind the JWT verifier layer (`app.rs:99`) | VERIFIED-IN-SOURCE |
| `kinds` param | `api.rs:1346-1356` upper-cases, drops unknown, empty-after-filter => 400 (`api.rs:1400`); graph-gw only sends a validated subset (`resolvers.ts:62-63`) | MATCH for graph-gw's usage |
| response keys | `store/inbox.rs:395-410` `InboxPeerDto` renames `peerId, username, displayName, lastEventAt, unreadCount, itemCount`; unit test pins JSON at `inbox.rs:669`; SQL cap `MAX_INBOX_PEERS` bound at `inbox.rs:557` | MATCH (static) |
| error envelope (`ApiErrorBody`, `upstream.ts:331`) and `X-Request-Id`/`traceparent` pass-through | not checked field-by-field here | NOT_VERIFIED — REQUIRES ISOLATED VALIDATION |

No differential/contract test was executed for either route against graph-gw; both Rust services are written-never-compiled (see their own parts). So "preserved" = **source-level key match only**.

### Parity table
| Area | Status |
|---|---|
| API/routes | N/A (retained) — upstream contracts MATCH statically (above) |
| business logic / DB / Kafka / Redis / workers / integrations | N/A — graph-gw owns no state; no Kafka/Redis/DB |
| observability | retained legacy (`src/metrics.ts`, `tracing.ts`) |


## Entry 6 — Entry #6 integrations-svc (Python/FastAPI)

### Parity table
| area | verdict | reason |
|---|---|---|
| API/routes | PARTIAL (evidence stale) | route set equal; non-prod docs routes 404 (GAP, non-prod only); differential 0 unexpected on pre-edit source. |
| business logic | PARTIAL | OAuth, connect, send claim/resolve, refresh claim all read as equivalent (details below); post-edit code unexecuted. |
| database/RLS | PARTIAL | org-scoped `begin(Tenant)`; callback runs state lookup in `AuthPreContext` system scope then tenant scope (stricter than legacy bypass); startup `require_forced_rls` on 6 tables (main.rs:75). |
| Kafka | PARTIAL | outbox: murmur2 selected (workers.rs:83), idempotence on (as legacy `enable_idempotence=True`); consumer: group, topic, manual commit; see F-IS-04. |
| Redis | PARTIAL | authz guard + rate limit (D-06 open). |
| workers/jobs | PARTIAL | same constants; consumer purge tables identical (7, org_keys last). |
| external integrations | PARTIAL | Slack/Google/Microsoft endpoints hard-coded (provider/http.rs:`Endpoints::default`); mock-only evidence. |
| observability/OTel | GAP | no OTel; no size summaries; env-gated traceparent only. |


## Entry 7 — messaging-svc

### Parity table

| Area | Status | Reason (path:line) |
|---|---|---|
| API / routes | PARTIAL | 137/141 mapped; 4 recording routes absent (`R/src/app.rs`, no route; legacy `G/internal/api/api.go` recordings group, `/recordings/{id}` at ~line 296). Recurring meeting create + all series PATCH answer 501 (see F-MSG-01). `POST /inbox/items/MAIL/{id}/read` and conference calls: doc text in `messaging-svc-migration.md:1.1` still says 501 but source implements both (stale doc, F-MSG-17) |
| Business logic | NOT_VERIFIED | Large hand port; no executed test. Spot-checked parity (read-only): `callToken` (`G/internal/api/calls_token.go:90-175` vs `R/src/calls_api.rs:394-470`) MATCH incl. modes, 202 lobby, grant (publish+screenshare true, admin=host), 15 min TTL; idempotency gate set (12 routes) MATCH (`app.rs:103-122` vs `api.go:452-472`); internal-token check MATCH (`bliss_internal_auth::matches` == `internalauth.Matches`); signed media grant wire format MATCH (`R/src/media.rs:46-70` vs `G/internal/media/sign.go:72-76`) |
| Database / RLS | PARTIAL | Same schema/migrations. RLS: many Rust paths run under `begin_bypass()` = `begin_system(CrossOrgWorker)` (`R/src/store/mod.rs:122-127`, 70+ call sites); two-transaction deviation for calls (F-MSG-09). Migration runner semantics differ from Go (F-MSG-12). `require_forced_rls` startup check on 14 tables (`main.rs:34-49`) is Rust-only and stricter |
| Kafka | PARTIAL | Topics/groups/dedup/retry semantics ported; FNV partitioner MATCH (see claim table); per-row rejection/backoff NOT ported (F-MSG-04); lag gauge missing (F-MSG-08); no trace headers on produce/consume |
| Redis | PARTIAL | `mc:up:{org}:{user}` cache ported (`store/users.rs:33`); `mc:mail:*` read cache not read and NOT invalidated (F-MSG-14); `rl:*` token bucket not ported (F-MSG-05); cache uses first URL only (legacy: cluster client for comma-separated URLs, `ratelimit_shared.go:~110-130`) |
| Workers / jobs | PARTIAL | Sweepers faithful (5 rules + ring sweeper; `calls_sweeper.rs`); series top-up skipped (`calls_sweeper.rs:53`); recording start/stop in sweeper are no-ops; CLIs ported (4/4) |
| External integrations | PARTIAL | LiveKit token/webhook/DeleteRoom ported (`livekit.rs`); Egress recording absent; S3 blob backend absent; doc-converter client and map providers ported with buffering differences (F-MSG-03) |
| Observability / OTel | PARTIAL | HTTP RED metrics via `bliss_http_metrics::go`; `messaging_outbox_*`, `messaging_consumer_*`, `messaging_call_*` ported; `messaging_db_pool_*` renamed to `db_pool_*` so alerts at `infra/observability/prometheus/rules/saturation.yml:98,117` go blind (F-MSG-10); no OTel tracing (`main.rs` header); no `messaging_consumer_lag` |

### Claim verification

| Claim | Verdict | Evidence |
|---|---|---|
| recurring meetings / series edit / top-up 501 behind `TimeZoneResolver` | VERIFIED-IN-SOURCE (stronger than doc: unconditional because no resolver impl or wiring exists; title-only PATCH also 501) | `store/mod.rs:102`, `main.rs:164`, `recurrence.rs:56-90`, `calls_meetings.rs:86-100,594,755,780,906`, `calls_api.rs:880,933+`, `calls_sweeper.rs:53`, `apierror.rs:310`; GET and DELETE of a series are not 501 |
| recordings: `RECORDINGS_ENABLED` fails boot | VERIFIED-IN-SOURCE | `config.rs:286-293` (also 3 routes + signed download absent, F-MSG-02) |
| `MEDIA_BACKEND=s3` no crates | VERIFIED-IN-SOURCE (config validates S3 vars then refuses; no S3 client; `BlobStore` fs only) | `config.rs:271-285`, `main.rs:121`, `REQUESTS.md` NEW-CRATES-NEEDED |
| LiveKit token | VERIFIED-IN-SOURCE (parity with Go incl. grant shape and 202 lobby) | `livekit.rs:136-165`, `calls_api.rs:394-470` vs `G/internal/livekit/token.go:165-200`, `G/internal/api/calls_token.go` |
| LiveKit webhook | VERIFIED-IN-SOURCE (participant_joined/left, room_finished; egress events dropped) | `livekit.rs:225-290`, `calls_api.rs:520-595` vs `G/internal/api/recordings.go:150-227` |
| calls sweepers | VERIFIED-IN-SOURCE (30 s: top-up[gated], due, overdue, hostless, abandoned, empty-conference; 2 s ring sweeper; every replica, SKIP LOCKED) | `calls_sweeper.rs:36-215` vs `G/internal/api/calls_sweepers.go`; recording start/stop inside sweeps are no-ops |
| channels/DMs/threads/inbox/mail/attachments route parity | VERIFIED-IN-SOURCE for route presence: 137/141 legacy entries have a Rust route, zero extras, all with the same HTTP methods; the 4 gaps are the recording routes. Handler behaviour parity NOT VERIFIED (no differential) | script diff of `legacy_routes.txt` vs `app.rs`; group counts legacy: channels 28, calls 26, internal 13, conversations 13, messages 9, mail 9, channel-messages 8, threads 5, inbox 5, tasks 3, meeting-series 3, maps 3, attachments 3, users 2, media 2, others singletons |
| internal routes | VERIFIED-IN-SOURCE (13 legacy = 13 Rust: delivered, hydrate, channels/{id}/members GET+POST, channels POST, calls/blocked, calls/stints, mail/inbound, mail/{id}/attachments/{id}, mail/{id}/external-ref, hide-for-owner, read-for-owner, keys/rotate/{orgId}) | `app.rs:239-256` vs `api.go:232-285` |
| Kafka consumers auth.events, task.events.v1 | VERIFIED-IN-SOURCE (groups, earliest, in-place unbounded retry 1-30 s, permanent-error skip, 8-attempt park for task events, `consumed_events` dedup) | `consumer.rs`, `task_projector.rs` vs `G/internal/kafka/consumer.go`, `task_projection.go:111` (`taskProjectorMaxAttempts = 8`) |
| outbox FNV expected for Go producer | VERIFIED: legacy producer config is kafka-go `Hash{}` (no hasher -> FNV-1a 32) `G/internal/kafka/outbox.go:107`, kafka-go v0.4.48 (`G/go.mod:15`); Rust partitions explicitly with FNV-1a 32 + signed-int32 modulo + negate (`crates/bliss-kafka/src/partitioner.rs:1-30`, default `Partitioner::KafkaGoHash`, `producer.rs:57`; messaging poller does not override). Per-key partition mapping matches when the topic's partitions are contiguous 0..n. Note `RequireAll` -> `acks=all` + idempotence (superset) | see F-MSG-04 for the other outbox gaps |
| fleet-wide `rl:*` limiter NOT ported | VERIFIED-IN-SOURCE | `middleware.rs:6-8`, `main.rs:127-130`, F-MSG-05 |
| `messaging_consumer_lag` gauge | VERIFIED-IN-SOURCE (absent; legacy `main.go:392-401`) | no definition in `R/src` (grep) |
| org.deleted purge of 28 tables | VERIFIED-IN-SOURCE: Rust `ORG_PURGE_TABLES` (28) equals Go `orgPurgeTables` (28) element for element and in order (`R/src/store/purge.rs:20-49` vs `G/internal/store/org_purge.go:18-84`), plus the same 3 pre-loop tables (`message_delivery`, `call_participant_stints`, `call_participants`) with identical WHERE clauses, 2000-row ctid batches, `org_keys` last, DEK-cache drop, blob dir removal, same retry-vs-skip classification. Not purged in either: `task_discussions` (cascades via FKs), `consumer_dead_letters`, `consumed_events*`, `outbox`, `idempotency_keys` | |
| RLS bypass two-transaction deviation | VERIFIED-IN-SOURCE (documented and real; see F-MSG-09) | `calls.rs:1-14`, `calls_write.rs:280-300,609-613` |
| BW2-03 auth/crypto: kid-less tokens | NOT VERIFIED (Rust rule known: kid-less resolves only with exactly one active JWKS key; Go jwx default unknown) | `jwks.rs:196-208`, F-MSG-06 |
| hashtext vs hashtextextended | VERIFIED-IN-SOURCE (Go `hashtextextended($1,0)` crypto.go:638,719 and attachments.go:103; Rust bliss-crypto `hashtext($1)` pg.rs:76; Rust messaging attachments use `hashtextextended`, matching Go: `store/attachments.rs:179,436`) | F-MSG-07 |
| ciphertext envelope AAD compatibility with Go | VERIFIED-IN-SOURCE for format (AAD = org id UTF-8, `0x01|ver u16 BE|nonce12|ct+tag`); cross-implementation decrypt NOT VERIFIED (no corpus run for this service) | `envelope.rs:64,115` vs `crypto.go:360,399` |
| in-memory buffered uploads (DoS/limits) | VERIFIED-IN-SOURCE | F-MSG-03 |
| reduced MIME signature table | VERIFIED-IN-SOURCE | `media.rs:152` `detect_content_type` "A reduced http.DetectContentType", F-MSG-13 |
| SSRF in maps proxy/link previews | CONTRADICTED / NOT-FOUND: no user-controlled destination and no link-preview feature in either implementation | F-MSG-18 |


## Entry 8 — notification-svc

### Parity table
| Area | Verdict | Reason |
|---|---|---|
| API/routes | MATCH (source) | 11 routes, Go error envelope, HTML-escaped JSON + trailing newline (`gojson.rs`), CORS regexes ported (`api.rs:287-340` vs `httpapi.go:98-125`) |
| business logic | MATCH (source) / NOT_VERIFIED | per-kind projection, text templates, dedup UUIDv5 (see claim), billing notices, org-delete notices |
| database/RLS | PARTIAL, by design | no RLS (D-02b). HTTP uses `Access::User` (sets `app.org_id`+`app.user_id`, read by nothing); consumer/purge/outbox/push use system scope (`access.rs`) |
| Kafka | PARTIAL | batching/DLQ/savepoint isolation ported (`consumer.rs:686-760`). Recovery model differs: legacy calls `c.stop()` and restarts the process on any abandoned batch (`consumer.go:218-221,229-233`); Rust seeks back in-process (`consumer.rs:828-834,862-898`) |
| Redis | MATCH | authz guard only, `go-http` label and `allow_admins` (`main.rs:140-146`) |
| workers/jobs | MATCH (source) | push dispatcher retry-once-after-1 s, unregistered-token delete (`push.rs:~430-625` vs `dispatcher.go:77-122`); prune retention 7 d outbox published / 30 d consumed_events |
| external integrations | MATCH (source) | FCM v1 + OAuth JWT bearer (`push.rs:297-418` vs `fcm.go`), auth-svc org-admins lookup (`orgadmins.rs`) |
| observability/OTel | GAP | OTel server spans + Kafka W3C propagation not ported; panic recoverer not ported; 10 s `ReadHeaderTimeout` not ported (`api.rs:28-30`, doc `notification-svc-migration.md:101-102`); `authdiag` log lines intentionally dropped |

### Claim verification
* D-02a/b `device_tokens` global reassignment + cross-org visibility: VERIFIED-IN-SOURCE (see F-notif-01; `access.rs:1-14`, `repo.rs:346-395`).
* FCM HTTP v1 (ring RS256): VERIFIED-IN-SOURCE (`push.rs:297-418`): JWT header/claims `{iss, scope, aud, iat, exp=iat+3600}` identical to `fcm.go:157-173`, form POST to `token_uri`, token cached with 60 s early refresh, 401 clears cache and is transient, `UNREGISTERED`/`SENDER_ID_MISMATCH`/404/`NOT_FOUND` => unregistered, `INVALID_ARGUMENT` not. Not executed.
* Consumer batches (200 / 25 ms), DLQ, savepoint isolation, seek-back: VERIFIED-IN-SOURCE with the recovery-model difference in F-notif-02.
* FNV partitioner correctness for a Go producer: VERIFIED-IN-SOURCE. Legacy Go config: `Balancer: &kafka.Hash{}` for the outbox writer (`outbox.go:60`) and the DLQ writer (`consumer.go:113`), segmentio/kafka-go v0.4.48 (`go.mod:10`) whose `Hash` default is FNV-1a 32 with `int32(sum) % int32(n)` negated if negative. Rust `bliss-kafka/src/partitioner.rs:1-28` implements exactly that (contiguous `0..n` partition ids). Rust notification wiring leaves the default `KafkaGoHash` (outbox `KafkaPublisher::new(..)` with no `.partitioner`, DLQ `Producer::new`). One edge: Go with a nil key uses round-robin; Rust hashes an empty key to a fixed partition (DLQ messages with no source key only). Execution: only the old `plaintext_publish_lands_on_the_kafka_go_partition_in_order` evidence exists, and it predates the current producer (cross-cutting).
* Cross-org visibility: VERIFIED-IN-SOURCE (no org filter in list/mark-read SQL).
* Purge: VERIFIED-IN-SOURCE: `DELETE notifications WHERE org_id`, unpublished `outbox` rows, `device_tokens` (`repo.rs:324-336`) = Go `purgeOrg` + `push.PurgeOrg`.
* Workers (dispatcher 4/2048, retry-once, drop-on-full; prune 7 d / 30 d): VERIFIED-IN-SOURCE.
* OTel / recoverer / ReadHeaderTimeout gaps: VERIFIED-IN-SOURCE (documented absences; F-notif-03).


## Entry 9 — region-bridge (Go, no Rust)

### Legacy surface (verified by reading + counts)
- `$W/services/region-bridge/` Go: 2,767 lines, 2 test files only (`internal/bridge/import_test.go`, `internal/health/health_test.go`; `find -name '*_test.go'`). Dockerfile + README present. Docs `docs/CROSS-REGION.md` claim guard/topology/config tests and `NATS_TEST_URL` integration tests that do not exist in tree (doc claim only).
- Behaviour (per `region-bridge-migration.md` §1-6, DOC-ONLY for line-level, consistent with source file layout): per-region sidecar replicating an explicit Kafka topic list over NATS JetStream; default `BRIDGE_TOPICS=routing.events.v1`; DLQ topic `region-bridge-dlq`; export group `region-bridge`; JetStream streams `EVENTS_OUT_<REGION>` / `EVENTS_IN_<REGION>`; durable consumer `bridge-import-<region>`; headers `X-Origin-Region`, `X-Bridge-Hops` (MaxHops=1), `X-Kafka-Topic`, `X-Kafka-Key`, `Nats-Msg-Id=<topic>-<partition>-<offset>`; kafka-go `Hash` (FNV-1a) partitioner on import; `acks=all`; HTTP `/healthz /readyz /status /metrics`; 8 `region_bridge_*` metrics.
- Producer/consumer topic in Kafka: `routing.events.v1` is produced/consumed by auth-svc (legacy `services/auth-svc/app/routing/events.py`; consumer started only when `SITE_ENDPOINT_MAP` set: `services/auth-svc/app/main.py:97-105`).

### Evidence of deployment (all read-only; no docker run)
| Location | Finding | Verdict |
|---|---|---|
| `PROD/docker-compose.prod.yml` | `grep -i "region-bridge\|nats\|crossregion\|BRIDGE_"` = no match (checked incl. uncommitted modifications; `docker-compose.prod.yml` is `M` in git status) | not in prod stack |
| `PROD/docker-compose.yml:414,434` | `nats` + `region-bridge` services, `crossregion` profile (dev opt-in) | dev only |
| `PROD/docker-compose.crossregion.yml:1-25` | header: "OPT-IN OVERLAY, deliberately not part of the running production stack"; safe with no peer (export-only) | opt-in |
| `PROD/docker-compose.crossregion-gateway.yml` | `ls` of `PROD/` compose files: file ABSENT (list: billing-staging, crossregion, prod, recording, registry, base) | absent; peer reachability cannot be proven from repo |
| `PROD/infra/kafka/create-topics.sh:95,101,126` | creates `routing.events.v1` (compacted) and `region-bridge-dlq`; script is prod `kafka-init` entrypoint (`docker-compose.prod.yml` kafka-init `entrypoint: ["bash","/create-topics.sh"]`, ~796) | topics exist in prod Kafka, nothing bridges them |
| `PROD/infra/observability/prometheus/rules/saturation.yml:205-219` | `auth-routing-*` lag excluded: "single-site deployment leaves SITE_ENDPOINT_MAP unset ... capacity reporter keeps producing ~2.9k events/day onto routing.events.v1" | prod is single-site, no routing consumer |
| `PROD/Jenkinsfile:137-141,503`; `.github/workflows/ci.yml`; `.github/dependabot.yml` | CI build + go vet/test + govulncheck only; `deploy-prod.yml`/`rust-services.yml` no match | CI only |
| `PROD/infra/nats/region-{a,b}.conf`, `scripts/gen-nats-certs.sh`, `scripts/render-nats-conf.sh` | configs/scripts exist; no evidence rendered/applied | tooling only |
| `PROD/docs/PERFORMANCE_REMEDIATION_STATUS.md:122,221` | "does not exist in docker-compose.prod.yml ... no running container" (prior audit) — DOC-ONLY | prior live check |
| Rust side: `auth-svc/src/main.rs:126-132`, `routing_workers.rs:3-12` | Rust auth-svc reproduces the routing consumer (only when `SITE_ENDPOINTS` non-empty) and the always-on capacity reporter producing `site.capacity.reported` onto `routing.events.v1` | region-bridge-adjacent functionality IS ported in auth-svc (unvalidated) |

Cannot be proven from the repo (and not checked, by rule): any other host/region, `.env.prod` values, running containers, Kafka consumer-group `region-bridge` membership, topic traffic, firewall for port 7222. So "not deployed" = **audited compose files only**; reachable only via the owner's read-only inventory (`region-bridge-migration.md` §8 items 1-5).

### Parity table
All rows (API, logic, DB, Kafka, Redis, workers, integrations, observability): **NOT_IMPLEMENTED**. Redis and DB: not used by legacy.


## Entry 10 — Entry #10 sticky-relay (Go to Rust)

### Parity table
| area | verdict | reason |
|---|---|---|
| API/routes | MATCH (11-18) | system parity: healthz, 404, HEAD, POST identical; /metrics identical series. |
| business logic (plan/event bytes) | MATCH (11-18; sources unchanged) | 313 planner pages, 56 events, 1,560 RFC3339 strings vs real Go packages; sha-identical sources. |
| database/RLS | N/A | none |
| Kafka partitioner | MATCH in source; evidence stale | FNV-1a 32 signed-mod-negate (crates/bliss-kafka/src/partitioner.rs:22-27) equals kafka-go `Hash`; sticky-relay uses the default `KafkaGoHash` (emit.rs:81 sets no `.partitioner(...)`). Legacy: `Balancer: &kafka.Hash{}` (services/sticky-relay/internal/emit/producer.go:`New`). 33,852 placements vs real kafka-go v0.4.48 (11-18). Post-edit code unexecuted. |
| Kafka producer config | PARTIAL (new behaviour) | legacy: acks=RequireAll, BatchTimeout 50 ms, kafka-go (no idempotence support). Rust: `acks=all`, `enable.idempotence=true` (producer.rs:50,95), `message.timeout.ms=10000`, client.id `sticky-relay`, compression none. Idempotent producer is NEW; needs `IDEMPOTENT_WRITE`/WRITE ACL on the real cluster: NOT VERIFIED. |
| Redis | N/A | none |
| workers/jobs | MATCH (11-18) | pending-retry/outage exactly-once, 9/9 outage checks. |
| external integrations | MATCH (11-18) | sticky-svc client request shape, 512-byte snippet, no redirects (documented deliberate difference). |
| observability/OTel | MATCH | no OTel in legacy; log lines/metrics byte-compared. |

### Claim verification
- FNV Hash partitioner vs legacy kafka-go: VERIFIED-IN-SOURCE (partitioner.rs:22-27; emit.rs; legacy producer.go `Balancer: &kafka.Hash{}`).
- Idempotent producer: VERIFIED-IN-SOURCE (producer.rs:50,95) and NEW vs legacy.
- rdkafka-vs-rskafka: VERIFIED-IN-SOURCE that current code is rdkafka (crates/bliss-kafka/Cargo.toml `rdkafka`; Cargo.lock has no rskafka). The claim that the evidence was produced with rdkafka: DOC-ONLY, unprovable.
- Evidence dir and revision: evidence/sticky-relay/ (2 scenario dirs), internal dates 2026-11-18 06:22Z; covers a Kafka client revision that was later edited.


## Entry 11 — Entry #11 sticky-svc (Python/FastAPI)

### Parity table
| area | verdict | reason |
|---|---|---|
| API/routes | PARTIAL / NOT_VERIFIED | all 5 business + health + metrics + docs routes exist; 405/404/307 shapes ported from integrations (differential-covered there). No sticky-svc differential evidence exists. |
| business logic | PARTIAL | transitions in src/domain.rs, watchdog claim SQL is textually equivalent to app/routes/internal.py (app.rs:482-501); tx-level consumer logic matches workers.rs:`process_message` vs consumer.py:`handle`. Never run since the edits. |
| database/RLS | PARTIAL | tenant `begin(Tenant)` for user routes, `CrossOrgWorker` scope for workers; startup RLS check present (config says non-superuser, forced RLS). Only an earlier isolated PostgreSQL run is claimed (DOC-ONLY). |
| Kafka consumer | PARTIAL | edge cases below; rebalance/outage/TLS never run. |
| Kafka outbox | PARTIAL | Murmur2 selected (workers.rs:232). |
| Redis | PARTIAL | authz guard + rate limit; Rust Redis tests never run. |
| workers/jobs | PARTIAL | prune CLI written; legacy script still invokes Python. |
| external integrations | MATCH | none (no outbound HTTP). |
| observability/OTel | PARTIAL/GAP | traceparent fixed (below); no OTel spans/export; size summaries service-local; stuck-gauge tracker present. |

### Claim verification
- OpenTelemetry/trace propagation (W3C traceparent fix): VERIFIED-IN-SOURCE. src/trace.rs: `TraceContext` has `[u8;16]` trace id and `[u8;8]` span id, `header()` formats `00-{32 hex}-{16 hex}-{flags:02x}` (trace.rs:48-55); random ids are non-zero (`random_nonzero`, :58-66); minted flags `01`; unit test asserts length 55 and round-trip parse (`a_minted_header_is_valid_and_fresh`). The old `u128` `{:016x}` formatting is gone (no `u128` in the file; only mentioned in the module doc). Header emitted only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set and non-empty (trace.rs:`enabled`, config.rs:110, workers.rs:243-250), matching legacy (`setup_tracing` early return, `inject_headers` per record). OTel spans/export: NOT IMPLEMENTED (no opentelemetry crate in Cargo.lock: 0 matches); legacy FastAPI/SQLAlchemy/httpx/asyncpg instrumentation absent, a GAP only if tracing is enabled (committed compose files set no OTEL variable). NOT VERIFIED by execution.
- Request/response size summaries: VERIFIED-IN-SOURCE (http_size.rs; HELP strings with trailing space as the instrumentator; count and sum only); never run.
- Consumer edge cases: VERIFIED-IN-SOURCE equivalent for: malformed JSON skip, non-dict skip, required ids by Python truthiness, `uuid.UUID(str(v))` check -> `id_not_a_uuid` skip, `senderId` only when not null, `statusVersion` int-or-0 (bool counts as int), dedup claim in the same transaction, int4 overflow classified `rejected_by_db` only when a write is reached, SQLSTATE 22/23 permanent else transient with whole-batch seek-back, org.deleted purge of `sticky_pins` only (legacy `_TABLES` = sticky_pins) with unparsable id -> `rejected_by_db`. Differences: reconnect/retry backoff base/caps match (1-30 s).
- Outbox murmur2: VERIFIED-IN-SOURCE and re-derived. Legacy producer = aiokafka `LazyKafkaProducer` (acks=all, idempotence on; services/shared/kafka_lazy_producer) with default partitioner = murmur2 & 0x7fffffff % n. Rust `murmur2` (partitioner.rs:52-85) matches Kafka's Java `Utils.murmur2`; I recomputed with an independent Python port: "21" -> -973932308, "foobar" -> -790332482, "abc" -> 479470107, "a-little-bit-long-string" -> -985981536, "a-little-bit-longer-string" -> -1486304829, and the two UUID keys -> partitions 2/11 and 1/1 at n=3/12, all equal to the Rust test vectors. Note the key assumption that partition ids are 0..n-1. Never compiled.
- Legacy auth.py question: see F-SS-01.
- DOC-ONLY: "107 legacy tests pass", "316 workspace tests", all PASS rows in the acceptance matrix.


## Entry 12 — task-svc

### Parity table
| Row | Verdict | Reason |
|---|---|---|
| API / routes | MATCH (paths+methods), PARTIAL (behaviour) | 38/38 registered. `recurrence.deadline` -> 501 vs legacy 201 (`create.rs:386`). Field-level response parity of analytics/export NOT_VERIFIED. Axum static-vs-param matching (`/tasks/analytics/overview` vs `/tasks/{task_id}/...`, `/assignees/me/*` vs `/assignees/{id}/*`) NOT VERIFIED — REQUIRES ISOLATED VALIDATION. |
| business logic | PARTIAL | Recurrence maths matches legacy line-for-line on read (`calendar.rs:428-560` vs `schedule_worker.py:49-190`). `resolve_deadline` DAYS/FIXED_TIME unavailable (`deadline_rules.rs:69-78`). Idempotency fingerprint serialization UNVERIFIED (`create.rs:25-29`). |
| database / RLS | MATCH (source) | Same migrations; startup `require_forced_rls` for 6 tables (`main.rs:73-80`); handlers use `Tenant`/system scope. FORCE state of all 11 policies shown for the migration runner in `evidence/phase0/postgres-suites.txt` (older revision of bliss-db, not of this crate). |
| Kafka | MATCH (source) | topics/group/offset/batch/retry/8-attempt give-up identical on read (`consumer.rs:60-75` vs `consumer.py:44-110`); outbox partitioner murmur2 (`main.rs:175`); lock key `taskboard:task:outbox-drain` identical, both via `pg_try_advisory_xact_lock(hashtext(..)::bigint)`. Differences: offset commit is `CommitMode::Async` (`bliss-kafka/src/consumer.rs:149-150`) vs aiokafka awaited commit; no consumer OTel spans. |
| Redis | PARTIAL | Authz guard (shared crate). Rate limiter: same numbers/scope, NOT slowapi buckets (`middleware.rs:17-27`). Fail-open on Redis error kept (`middleware.rs:83`). |
| workers / jobs | PARTIAL | Sweeper and outbox MATCH on read; schedule worker blocked for DAYS/FIXED_TIME rules; prune CLI renamed (ops scripts still call the Python module, F-task-07). |
| external integrations | MATCH (source) | messaging-svc internal client (GET members with `orgId`,`callerId`, `X-Internal-Token`, 2 s connect/5 s total) `messaging.rs:160`; internal routes use constant-time `bliss_internal_auth::matches`, fail closed (`internal.rs:39`). |
| observability / OTel | PARTIAL | RED metrics + stuck-consumer gauges + authz counter wired; `http_request_size/response_size_bytes`, spans, DB/Kafka tracing not ported (observability only). |

### Claim verification
| Claim | Verdict | Evidence |
|---|---|---|
| 501 for any `recurrence.deadline` | VERIFIED-IN-SOURCE | `create.rs:386-388`, `deferred.rs:227-236,470,538-543` (also for RELATIVE minutes/hours) |
| `resolve_deadline` RELATIVE+DAYS and FIXED_TIME need the resolver | VERIFIED-IN-SOURCE | `deadline_rules.rs:160-176`; legacy `deadlines.py:89-117` (`_wall_clock_to_utc`, fold=0). RELATIVE MINUTES/HOURS: no zone data needed, result equals legacy (legacy constructs `ZoneInfo(rule.tz)` first which can only fail on an unknown name; creation validated it) |
| any `TimeZoneResolver` implementation wired in `main.rs` | CONTRADICTED (none) | only `UnconfiguredResolver` (`main.rs:113`); see F-task-03 |
| "recurrence maths is not zone-dependent in legacy" | VERIFIED-IN-SOURCE | `schedule_worker.py` `next_occurrence`, `first_occurrence`, `_latest_due_occurrence` use only `timedelta`, `replace`, `.weekday()`, `.date()` on the UTC-aware datetimes read from the DB (no `ZoneInfo` import in that file; `grep ZoneInfo` over `app/` hits only `deadlines.py`, `schemas.py`). The only zone use in the whole service: `deadlines.py:89-117` (resolve) and `schemas.py:55-63,148` (zone-name validation, FIXED_TIME vs start-time check). Rust `calendar.rs:428-560` mirrors them with no zone. The D-T1 packet's "DAILY/WEEKLY/MONTHLY next_run" bullet is therefore wrong, as the doc says. Behavioural note: legacy weekdays/days are UTC, so a local-time series drifts across DST — preserved |
| every legacy route mapped to Rust (analytics x4, export, reassign x2, comments x4, review, availability x3, projects x6, schedules x3) | VERIFIED-IN-SOURCE (registration) | `app.rs:191-281` vs `routes/*.py` decorators; 38 = 38. Per-route behaviour not diffed field by field |
| D-06 rate limits at legacy numbers | VERIFIED-IN-SOURCE (numbers/scope), NOT bucket-compatible | legacy `rate_limit.py` 600/min default + `@limiter.limit` at `tasks_export.py:44` (15), `availability.py:73,107` (60, 60); Rust `middleware.rs:51-67` |
| duplicate bearer verification fixed (one verify per request) | VERIFIED-IN-SOURCE (static) | see Security notes; runtime NOT VERIFIED |
| consumer / outbox / org purge parity | VERIFIED-IN-SOURCE (static) | consumer handlers and SQL identical on read (`consumer.rs:160-370` vs `consumer.py:316-560`); org purge 9 tables same order (`purge.rs:30-40`); outbox lock key and worker constants (`MAX_PUBLISH_ATTEMPTS 600`, `1 MiB`) match `shared/outbox_dlq/outbox_dlq.py:66,71` |
| outbox partitioner is murmur2 (legacy Python) | VERIFIED-IN-SOURCE | Legacy producer is a bare `AIOKafkaProducer(bootstrap_servers, **security, enable_idempotence=True, acks="all")` (`shared/kafka_lazy_producer/kafka_lazy_producer.py:55-66`, no `partitioner=` argument) => aiokafka `DefaultPartitioner` (murmur2 of key bytes, `& 0x7fffffff`, modulo ALL partitions). Rust `main.rs:171-177` sets `Partitioner::Murmur2`; algorithm `bliss-kafka/src/partitioner.rs:50-90` is Kafka's Java `murmur2` (seed `0x9747b28c`, tail handling as Java) with reference-vector unit tests (never run). Key = `outbox.kafka_key` string bytes in both. Default of `KafkaPublisher` remains the Go FNV partitioner (`bliss-outbox-worker/src/lib.rs:74`), so a service that forgets `.partitioner(..)` silently changes partitions |
| `/readyz` 3 s bound, middleware stack present | VERIFIED-IN-SOURCE | `app.rs:289-310`, `main.rs:130-139` (layer order matches legacy: CORS > body size > security headers > request id > principal > rate limit) |


## Entry 13 — telemetry-svc

### Parity table
| Row | Verdict | Reason |
|---|---|---|
| API / routes | MATCH (registration) / NOT_VERIFIED (behaviour) | 10/10 (`api.rs:242-262`). Pydantic/FastAPI error shapes are re-implemented by hand (`interval_wire.rs`, `validate.rs`) and approximated (documented). HEAD on GET routes answered by axum (legacy 405). |
| business logic | PARTIAL (documented approximations) | derived-id namespaces identical: `intervals.rs:22` = `intervals.py:44` (`0b8f2c6e-...`), `activity.rs:28` = `security_mirror.py:35` (`6f1f5a0e-...`). Interval UUID seed text `"{org}:{user}:{device}:{source}:{client}"` equals legacy `intervals.py:52` for non-null device. Reconcile/anomaly/rollup math NOT diffed here. |
| database / RLS | MATCH (static) | see Security notes and startup RLS list |
| Kafka | MATCH (static) | topics/group/`latest`/batching same as legacy docstring; no DLQ in either |
| Redis | PARTIAL | authz guard + rate-limit store; buckets not slowapi-compatible (D-06) |
| workers / jobs | PARTIAL | written; non-UTC rollup refused; CLI names differ from the Python module commands used by `scripts/telemetry-prune.sh` |
| external integrations | MATCH (static) | task-svc attribution call, auth-svc audit forwards, messaging-svc meeting sync (`meeting_sync.rs`) written; none exercised |
| observability / OTel | PARTIAL | RED metrics, stuck-consumer gauges, `traceparent` propagation gated on `OTEL_EXPORTER_OTLP_ENDPOINT`; no spans, no `http_request_size/response_size` |

### Claim verification
| Claim | Verdict | Evidence |
|---|---|---|
| reported startup-check fix: `meeting_sync_state` wrongly required FORCE RLS | VERIFIED-IN-SOURCE | frozen snapshot `main.rs:139` lists it; working copy `main.rs:147-166` omits it with explanation; legacy `0014:34-45` gives it no RLS. Fix post-dates the handoff (working copy mtime 08:23Z, snapshot sha differs) |
| desktop sampler / ingest-token path required vs legacy behaviour | NOT-FOUND in legacy HEAD, and CONFIRMED REMOVED (so nothing to port) | legacy HEAD: only 10 route decorators (`routes/*.py` grep), `app/` has no `agent`, `otlp_bridge`, `otlp_logs`, `sessionizer`; `ingest_tokens` referenced only by `org_purge.py` and DDL. Git: `routes/agent.py` (added fbe20559, 2026-08-13), `routes/otlp_bridge.py`, `otlp_logs.py`, `sessionizer.py` (added a29c78fd, 2026-08-25) were all DELETED by commit `10d17352` "remoing external activity tracking" (2026-09-07), an ancestor of HEAD 63ecf26b (`git merge-base --is-ancestor` true; branch Prod-Sid). That commit (94 files, -8,272 lines) also removed `apps/extension/`, `apps/desktop/src/main/activity-agent.ts`, `packages/app/src/features/{ConnectedAgents,BrowserExtensionProvisioning,DeviceActivitySettings}.tsx` and related policies. In-repo docs say the same: `docs/FEATURE_INVENTORY.md:52` ("apps/extension was removed on 2026-09-07 (commit 10d17352), together with device pairing and the desktop activity agent"), `docs/PHASE_7_DOCUMENTATION_CLOSURE_REPORT.md:33` (leftovers: `ingest_tokens`, telemetry `Source` value `extension`). Current clients only call `POST /telemetry/beacon`, `POST /telemetry/intervals`, `GET|PUT /telemetry/settings` (`packages/shared/src/api/client.ts:663,677`); the Windows desktop tracker (`apps/desktop/src/main/activity-tracker.ts`, `activity-outbox.ts`) feeds `/telemetry/intervals`. The only "desktop sampler" surface left is beacon `source:"desktop"` (`schemas.py:91`) and `app.focus`/`os.idle` spans -> `legacy_os` intervals, ported (`beacon.rs`, `intervals.rs`). This resolves owner question Q-TELEM: the production image is built from this tree and the feature is retired. The REQUESTS.md/INVENTORY phrasing "absent in legacy" is true but undersells it; it should say "removed on purpose" |
| 12 routes parity | VERIFIED-IN-SOURCE (registration) | 10 API + healthz/readyz (+metrics) `api.rs:242-262`, `main.rs:92-104` |
| rate limits (default 600, beacon 120, intervals 60, export 10) | VERIFIED-IN-SOURCE (numbers/scope); bucket compat not provided | `ratelimit.rs:40-43,57-72` vs legacy decorators/`rate_limit.py` |
| rollup timezone | VERIFIED-IN-SOURCE: UTC-only, otherwise startup refusal | `config.rs:158-165`; production value not determinable |
| org purge omits `meeting_stints`, `activity_devices`, `activity_ingest_counters` | VERIFIED-IN-SOURCE (legacy and Rust identical) | `org_purge.py:39-58`, `purge.rs:27-40`; not pruned elsewhere either (F-telem-01) |
| consumer parity | VERIFIED-IN-SOURCE (headline settings only) | `consumer.py:44-137` vs `consumer.rs:63-112`; event-to-row mapping (`event_map.py`, `event_mapping.py` vs `event_mapping.rs`) not diffed here |


## Entry 14 — ws-gateway

### Parity table
| Area | Status | Reason / location |
|---|---|---|
| API/routes | PARTIAL | 8/8 routes present. Body limit: `DefaultBodyLimit::max(8 MiB)` applied to ALL routes (`bin:1227`) so `/presence/query` buffers up to 8 MiB before its own 1 MiB check (`bin:1171`); Go uses `MaxBytesReader(1<<20)` (`presence_http.go:~62`). Push >8 MiB: 413 vs Go 400 (documented). |
| Business logic - hello/replay | MATCH (read) | Redis-read failure: modern client gets `replay.failed{unavailable,retryable,retryAfterMs}`, legacy client keeps socket open, no `replay.done` (`bin:906-923`) == Go `hello.go:88-98` + `replay.go:failReplay(closeLegacy=false)`. Hydrate failure: modern -> `replay.failed`; legacy -> **Go closes with 1013 "replay unavailable"; Rust returns `Err(())` -> `WorkerOut::End` -> `break` with NO close frame** (`bin:941,476-478,763`). See F-ws-07. |
| Business logic - renewal | MATCH (read) | `decide_renewal` (`renew.rs:108-123`) == Go `handleAuthRenew`: identity -> session -> expiry-shorter; authz refusal details `stale_authorization`/`authorization_unavailable` (`renew.rs:127`) exist in `bliss-authz` (`lib.rs:84-86`). Nudge: <=3 per exp, lead floored at 2 pings (`renew.rs:57-87`) == Go `renewNudge`. |
| Business logic - presence transitions | PARTIAL (read) | Batch 200 ms / snapshot TTL 300 ms / grace 5 s present (`presence_service.rs:47-49`); reaches other nodes only via peer push. Not read line-by-line. |
| Signalling / call relay | MATCH (read) | `signalling.rs:~360-480` vs `server/signalframes.go` + `signal/dispatcher.go`: same-org FRESH-presence gate (3 s positive cache), block check (5 s cache, invite uncached, error = unreachable), server-stamped `fromUserId`, `toUserId` cleared, `call.resolved` echo to sender's other devices on accept/decline, `rtc.rate_limited`, `rtc.peer.unreachable{offline}`, same-user/empty-target drops, field-length bounds. |
| Peer push signing | MATCH (read) | role `ws-gateway-peer` (`push.rs:48`); Ed25519 JWT iss `ws-gateway`, aud `["ws-gateway-internal-push"]`, sub=role, jti, iat, exp+30 s, `bh` = base64url SHA-256 of body (`push.rs:~110-135`) == `svcjwt.go:MintPushJWT`; verifier: role = key that verified, sub must equal role, lifetime<=60 s, skew 5 s, body hash constant-time, replay guard 250k fail-closed (`push.rs:~215-330`). Wire compat with Go never exercised. |
| authz_watch | MATCH (read) | Redis pub/sub (NOT Kafka), same channels, same parsers (`rfind(':')`, version>=1; org `:1`/`:0` single char) as `authzver.ParseAnnouncement/ParseOrgAnnouncement`; close only connections with older `av` (== `Hub.CloseUserBelow`), org close only on suspend; reconnect with backoff (Go's `Watch` just returns when the channel closes - Rust is more resilient). |
| Token renewal / expiry | MATCH (read) | ping-tick expiry close "token expired", per-tick `guard.check` close "authorization changed" (`bin:785-804`), `auth.renew` in ordered worker (`bin:487-514`), membership delta presence reconcile. |
| Turn credentials | MATCH (read) | `turn.rs` == `server/turn.go`: `exp:userId`, HMAC-SHA1 base64, ttl 3600, STUN-only degradation, `no-store`; metric `offered/unavailable`. |
| WS auth | MATCH (read, shared lib out of scope) | Bearer header else `?token=` (`bin:1102-1109`) == `presence_http.go:11-18` (token in URL = legacy weakness preserved). Origin: exact scheme+authority, `null`/`file://`/`app://` always, loopback only when configured origin not https, empty Origin rejected (`gateway.rs:335-380`) == `origin.go:isAllowedOrigin`. JWT validation delegated to `bliss-auth` (iss/EdDSA/JWKS) - not audited here. |
| Tenant isolation | MATCH (legacy-equivalent) | No subscribe frame; delivery keyed by `user_id` (Hub), presence keyed by org, signalling gated by same-org presence; `/presence/query` is NOT org-filtered (cross-org online-status oracle for any known user id) - identical to Go (`presence_http.go:~85-92` comment). |
| Frame limits / backpressure | MATCH (read) | read limit 32 KiB (`bin:281-282` == Go coder/websocket default, `relay_fields.go:6`); constants `frames.rs:20-51` == `frames.go:42-101` (ping 256 B, hello 512 B, ack 8 KiB, renew 16 KiB, 250/s burst 500, violation 2/s burst 50, hello 10 s, user hello 0.2/s burst 6, worker queue 32 frames/256 KiB); per-connection queue 64, full => shed (`gateway.rs:7,209-247`) == Go `sendChanCap=64`; write timeout 10 s. |
| Redis / Cluster | GAP (not a current prod regression) | Go: >1 comma-separated `REDIS_URL` => `redis.NewClusterClient` + hash-tagged keys (`store/store.go:93-107`). Rust: refuses at startup (`bin:1244-1250`, `delivery.rs:redis_url_from_env`). **Production uses a single `redis:7.4-alpine` container** (`/home/blisswork/projects/Bliss-Work/Bliss-Work/docker-compose.prod.yml:606-632,695`; REDIS_URL comment `:610`; header note `:88-90` says replicating Redis is a different project; gateway is a singleton `:1215`). So the refusal is a future-scale blocker, not a regression for today's topology. |
| HTTP server timeouts | GAP | Go `ReadHeaderTimeout 10s, Read/Write 15s, Idle 60s` (`cmd/ws-gateway/main.go:~255-275`, `cmd/delivery-svc/main.go:~118-124`). Rust `axum::serve(listener, app)` with none (`bin/ws-gateway.rs:1586`, `bin/delivery-svc.rs:205`). Slowloris exposure on `/internal/push`, `/presence*`, `/readyz` unless Caddy fronts it with its own limits. |
| Observability / OTel | GAP | No `opentelemetry*` crate anywhere in `Cargo.lock`; Go `tracing.Init` + otelhttp (`cmd/ws-gateway/main.go:~50-62,~330-345`) and Kafka header carriers absent. Metrics: ws_*/http_requests_total ported (names spot-checked: all `ws_metrics::`/`metrics::` identifiers used by the bins exist); no `go_*`/`process_*`. |
| Panic recoverer | GAP | none (grep `catch_unwind`/`CatchPanic`: no hits). A panicking background task (fanout, revoke, authz_watch, ack, node_refresh) dies silently; `task.await` results are discarded at shutdown (`bin:1605-1609`). Go: `safego.Go` + `recoverer`. |
| Graceful shutdown | GAP | SIGINT only (`bin:1580-1585`); see F-ws-01. |
| Kafka partitioner | MATCH | Only producer = parker; Go `&kafka.Hash{}` (`durable/park.go:136`) == Rust default `Partitioner::KafkaGoHash` (`bliss-kafka/producer.rs:64`, `partitioner.rs:1-30`), key = eventId else `topic/partition/offset` (`park.rs:98-103`). Rust adds `enable.idempotence=true` (benign). |

### Claim verification (task list)
| Claim | Verdict | Evidence |
|---|---|---|
| Replay Redis-read failure semantics | VERIFIED-IN-SOURCE (+1 deviation F-ws-07 for hydrate) | `bin:906-923` vs Go `hello.go:88-98`, `replay.go:123-135` |
| Redis Cluster: legacy uses cluster client? | VERIFIED | Go `store/store.go:93-107`; Rust refusal `bin:1244-1250`; prod single-node `docker-compose.prod.yml:606-632`; refusal NOT a current-prod regression |
| HTTP server timeouts | NOT-FOUND (gap) | `bin:1586`, `delivery-svc.rs:205` |
| OpenTelemetry | NOT-FOUND (gap) | no otel crate in lock; Go `tracing.Init` |
| Panic recoverer | NOT-FOUND (gap) | |
| Signalling / call relay | VERIFIED-IN-SOURCE | `signalling.rs`, Go `signalframes.go`/`dispatcher.go` |
| Peer push signing | VERIFIED-IN-SOURCE (wire parity by reading only) | `push.rs`, `peer.rs`, `svcjwt.go` |
| authz_watch = Redis pub/sub | VERIFIED-IN-SOURCE (docs correct; brief's "Kafka" is wrong) | `authz_watch.rs:35-36,116-170`, `authzver.go:43,48,248-333` |
| Token renewal | VERIFIED-IN-SOURCE | `renew.rs`, `bin:487-514,785-811` |
| Presence transitions | PARTIALLY VERIFIED (structure/constants only) | `presence_service.rs:35-49` |
| Turn credentials | VERIFIED-IN-SOURCE | `turn.rs`, `turn.go` |
| WS auth: token in query, origin, tenant isolation | VERIFIED-IN-SOURCE (legacy weaknesses preserved) | see notes |
| Frame limits / backpressure | VERIFIED-IN-SOURCE | `frames.rs:20-51`, `gateway.rs:7` |
| Kafka producers' partitioner | VERIFIED (kafka-go Hash both sides) | `park.go:136`, `producer.rs:64`, `partitioner.rs` |


## Entry 15 — delivery-svc

### Parity table
| Area | Status | Reason |
|---|---|---|
| API/routes | PARTIAL | 3/3 routes; no HTTP timeouts (Go 10/15/15/60 s); `/readyz` 3 s ping, plain text OK (`bin/delivery-svc.rs:25-31`) |
| Business logic | MATCH (read) | recipients table identical to `contract.go` (read side by side: `contract.rs:~150-215` vs `contract.go:60-130`); `delivery_payload` byte-compat logic OK (see Claims); compact 33-byte record; score from `occurredAt` else wall clock |
| Database/RLS | n/a | |
| Kafka | PARTIAL | group `delivery-svc`, `latest` for new group, manual commit after durable, serial records (`route_consumer.rs:~134-410`); Go heartbeats independently of processing, Rust consumer must keep polling: >5 min Redis outage => group eviction (finding 19, OPEN, confirmed: `bliss-kafka/consumer.rs:57-72` sets only `session.timeout.ms`, no `max.poll.interval.ms`). Commit via `CommitMode::Async`, errors only logged. Any `recv()` error ends the connection and rebuilds the consumer after 1 s (Go's reader retries in place). |
| Redis | PARTIAL | commands identical to Go `AppendOutboxMulti` (`bliss-redis/lib.rs:403-436`); `ignore_errors` pipeline attributes failures per recipient; no cluster; **Redis TLS options ignored** (F-del-02) |
| Workers/jobs | MATCH (read) | per-node push queues 128/256 workers/30 s idle/3 attempts; stuck gauge ticker; 5 s attempt timeouts; give-up lookups after 30 s |
| External integrations | MATCH (read) | signed push to `/internal/push` (`pushclient.rs`); status!=200 => error; unreadable 200 body => all accepted (as Go) |
| Observability/OTel | PARTIAL | tracing subscriber now installed (`bin/delivery-svc.rs:85-90`); metrics names ported; no OTel spans/traceparent; no Go runtime collectors |

### The seven findings the audit file leaves not-fixed (`delivery-svc-audit.md`)
The file labels **6 as "open"** (19, 20, 21, 22, 23, 26), **1 "accepted"** (24) and 1 "inherited, not changed" (25); INVENTORY_16 (`INVENTORY_16_COMPLETION_MATRIX.md:27,127`) rolls 24 into "7 open/accepted". Status from source:
| # | Doc status | Source verdict |
|---|---|---|
| 19 consumer leaves group after >5 min outage (`max.poll.interval.ms`) | open | CONFIRMED OPEN - `bliss-kafka/src/consumer.rs:57-72` has no override knob; `route_consumer.rs:30-33` documents it |
| 20 refusal classification only WRONGTYPE | open | CONFIRMED OPEN - `bliss-redis/src/lib.rs:45-48` (`wrongtype`/`wrong kind of value` only) vs Go `durable/classify.go:44-66` (also generic `ERR `) |
| 21 no OTel consumer spans/trace propagation | open | CONFIRMED OPEN - `ReceivedMessage::w3c_traceparent` exists in shared crate (`consumer.rs:32`) but unused by `route_consumer.rs`/`fanout.rs` |
| 22 no HTTP timeouts / Go runtime collectors on health listener | open | CONFIRMED OPEN - `bin/delivery-svc.rs:205` |
| 23 `kafka_consumer_oldest_inflight_event_age_seconds` only moves on fetch/commit | open | CONFIRMED OPEN - `bliss-kafka/stuck.rs:76-112`; route consumer refreshes it per record (`route_consumer.rs:338`) but not on a timer |
| 24 case-sensitive JSON keys / top-level `null` | accepted | accepted deviation; `contract.rs:Event` has exact-case `rename` |
| 25 per-node batch carries a payload copy per recipient, 8 MiB/50k cap | inherited | `router.rs:group_by_node` (Arc-shared payload in memory, serialized per delivery) - unchanged |
| 26 `deploy/docker-compose.redrive.yml` lacks signing key / legacy flag | open | **STALE - actually fixed in source**: `R/deploy/docker-compose.redrive.yml` delivery-svc env now sets `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH: "true"` with an explicit comment referencing finding 26. The audit table was not updated. (`ws-gateway` overlay service also sets it.) |
So true not-fixed set from source = 19, 20, 21, 22, 23 (open) + 24 (accepted) + 25 (inherited); 26 is closed.

### Verification of the "fixed" claims (doc says 20 fixed; table has 19 labelled `fixed`: 1-18 and 27 - the "20" in INVENTORY_16:127 and the task is off by one)
| # | Claim | Verdict | Evidence |
|---|---|---|---|
| 1 | tracing subscriber installed in delivery-svc bin | VERIFIED-IN-SOURCE | `bin/delivery-svc.rs:85-90` (`fmt().json().with_env_filter(log_filter(LOG_LEVEL))`, `try_init().ok()`; `tracing-subscriber` has `env-filter`,`json` features `Cargo.toml:30`). Note `EnvFilter::try_from_default_env` means `RUST_LOG` overrides `LOG_LEVEL` |
| 2 | stuck gauge computed on a 1 s ticker, first-failure CAS | VERIFIED | `route_consumer.rs:123-131,495-510` (`compare_exchange(0, since)`, ticker in `spawn`) |
| 3 | `on_commit` no longer per record | VERIFIED | `route_consumer.rs:338,348` (`on_batch_fetched(&batch[index+1..])`, `on_commit` once per batch) |
| 4 | outbox member byte-compat with Go | VERIFIED-IN-SOURCE (logic), NOT executed | `contract.rs:191-262` vs `contract/payload.go:61-83`: keys via `BTreeMap<String, Box<RawValue>>` = byte-order sort == Go's sorted map keys; key re-encoded by `serde_json::to_string` then `go_compact` (escapes `<>&`, U+2028/9 -> `<` etc. lower-case hex as Go); values: `RawValue::get()` verbatim then whitespace stripped outside strings + HTML-escape == `json.Compact(escape=true)`; no `members` => original bytes returned; non-object/invalid => original bytes; duplicate keys last-wins in both. Control chars <0x20 in keys: serde emits `\b \f \n \r \t \u00XX`, Go >=1.22 same. Residual risk: lone-surrogate escapes in `RawValue` validation; never differential-tested |
| 5 | serde `rc` feature / `Arc<RawValue>` | VERIFIED-IN-SOURCE | `pushclient.rs:26-37` `serialize_with`; `rc` still not enabled anywhere (`rust-services/Cargo.toml:serde` = derive only); `raw_value` enabled in `ws-gateway/Cargo.toml:29`; sole `Arc<RawValue>` serialized type. Compile unverified |
| 6 | invalid base64 never written as empty member | VERIFIED-IN-SOURCE | see Entry 16 trace |
| 7 | `-apply`/`-max`/`-topic` flag form | VERIFIED-IN-SOURCE (+gap) | `bin/outbox-redrive.rs:50-63` `normalize_args` + unit test `:73-79`. Gap: `-apply=true`/`-apply=false` (Go bool flag accepts) becomes `--apply=true`, which clap's `SetTrue` rejects; `-help`/`-h` unaffected |
| 8 | mistyped `-topic` exits non-zero | VERIFIED-IN-SOURCE | `bin/outbox-redrive.rs:125-136` (`fetch_metadata` error => exit 2; topic absent => exit 2; `topic_metadata.error()` => exit 2). Zero partitions with no error => exit 0 (== Go). Relies on librdkafka not auto-creating topics for the consumer (default false) - NOT VERIFIED against broker |
| 9 | invented `REDIS_CLUSTER_URLS` removed | PARTIAL | removed in delivery-svc/outbox-redrive (`delivery.rs:redis_url_from_env`), **still read first in ws-gateway** (`bin/ws-gateway.rs:1241`) - F-ws-04 |
| 10 | topic check aborts only on Unknown topic | VERIFIED | `delivery.rs:check_park_topic` (`UnknownTopicOrPartition` or zero partitions => Missing; other errors => Unverified/warn) == `park.go:130-157` |
| 11 | `/readyz` 3 s ping plain text; startup ping warn; protocol logged | VERIFIED | `bin/delivery-svc.rs:25-31,114,144-148` |
| 12 | `ws_redis_op_duration_seconds{purpose}` pre-created | VERIFIED-IN-SOURCE | `metrics.rs:104-112` |
| 13 | partial pipeline failure counted not-ok | VERIFIED | `router.rs:424-428` |
| 14 | AddrCache prune then drop-all | VERIFIED | `router.rs:AddrCache::put` |
| 15 | `null` member element -> `""` | VERIFIED | `contract.rs:54-58` |
| 16 | commit pacing 1 s | VERIFIED | `route_consumer.rs:COMMIT_INTERVAL`, `flush_commits` |
| 17 | broadcast consumer reconnects after Kafka error | VERIFIED-IN-SOURCE | `fanout.rs:482-575` per-connection `stop_tx/stop_rx`; tasks awaited after signal; `spawn` loop sleeps 1 s and rebuilds consumer (`:445-478`). Never run |
| 18 | persist vs park timeouts separated | VERIFIED | `fanout.rs:380-392` (5 s on persist only), Retrier attempt timeout = 5 s + 15 s + 5 s (`:490-496`) |
| 27 | tests/redis.rs pipelined-path test | VERIFIED exists, never run | `tests/redis.rs:91-146` `#[ignore]` |


## Entry 16 — outbox-redrive

### Parity table
| Area | Status | Reason |
|---|---|---|
| CLI | MATCH (+1 gap) | `-apply`, `-max`, `-topic` normalised (`:50-63`); `-apply=true` form unsupported (F-red-01); SIGTERM not handled (only `ctrl_c`, `:163`) vs Go SIGINT+SIGTERM |
| Business logic | MATCH (read) | classify: undecodable / expired (`> 24 h` of `scoreMs`, recipients still counted) / live (`redrive.rs:33-42`) == `redrive.go:80-110`; chunk 500; `would_write` in dry run (`redrive.rs:59-70`) == `main.go:75-82`; `--max` checked before reading (`:161`) == Go |
| Redis | MATCH | per recipient `ZADD key score raw`, `ZREMRANGEBYRANK key 0 -101`, `EXPIRE key 86400` in one non-transactional pipeline per chunk (`bliss-redis/lib.rs:403-436`) == `AppendOutboxMulti`; key `outbox:user:<id>` (unclustered only) |
| Kafka | MATCH | reads each partition from low watermark to the end offset observed at start, assign (no group join), `enable.auto.commit=false`, never commits/produces (`:114-169`) == `KafkaSource` (`redrive.go:130-205`); `group.id=outbox-redrive` is set but unused with `assign` |
| Exit codes | MATCH | 0 ok; 1 write failures or read error/interrupt; 2 config/topic/Kafka-metadata/Redis-open errors (`:42-45,207-215`) == Go 0/1/2 |
| Observability | MATCH | stats line identical; JSON tracing subscriber initialised (`:85`), default level info |

### Empty-entry protection - exact trace (the key claim)
Write path = only `Disposition::Live(record)` branch (`bin/outbox-redrive.rs:181-201`). `Live` is produced only by `redrive::classify` (`redrive.rs:33-42`), which first calls `park::decode(value)` (`park.rs:119-136`):
1. `serde_json::from_slice::<Record>` fails (not JSON, wrong types, `null` for `recipients`/`outbox`) -> `Err` -> `Undecodable` (counted, nothing written, left in topic). Payload-less tombstone: `payload().unwrap_or_default()` -> empty slice -> JSON error -> `Undecodable`.
2. `v != 1` -> `UnsupportedVersion` -> `Undecodable`.
3. `recipients.is_empty() || outbox.is_empty()` -> `Empty` -> `Undecodable`.
4. `STANDARD.decode(record.outbox)`: `Err` (invalid base64, bad padding, embedded newline, non-canonical trailing bits) -> `Encode("... not base64")` -> `Undecodable`; `Ok(bytes)` with `bytes.is_empty()` -> `Empty` -> `Undecodable`; only `Ok(non-empty)` passes (`park.rs:130-134`).
5. `age > 24 h` -> `Expired` (no write; recipients counted).
6. Otherwise `Live(record)`; `record.outbox_bytes()` re-decodes the SAME string with `unwrap_or_default()` (`park.rs:85-89`) - cannot fail after step 4 (identical input, deterministic), so the `unwrap_or_default` fallback to an empty `Vec` is unreachable on this path. It remains a latent footgun: any future caller using `outbox_bytes()` without `decode` would write empty members (the only other caller is the unit test `park.rs:251`).
Every error branch of the write itself: `append_outbox_pipeline` `Ok(per_key)` -> per-recipient failure counted into `stats.failed` (`:194-198`); `Err(_)` (pipeline/connection/timeout/short reply) -> whole chunk counted failed (`:199`); both lead to exit 1 ("run again"); the `Err` case may have partially written (idempotent ZADD, safe). Empty recipient id strings inside a valid record are NOT filtered (would write key `outbox:user:`), identical to Go (`Decode` does not check recipient content).
Go divergence in strictness only: Go `[]byte` JSON decoding ignores `\r\n` in base64 and accepts non-canonical trailing bits; Rust `STANDARD` rejects both => some Go-decodable (never Go-written) records would be `Undecodable` in Rust (kept in topic, safe direction).
Dry-run default: `apply: bool` default false (`:26-27`); in dry run the Redis client is created lazily and **no Redis command is issued** (`:185-188` `continue` before the pipeline), no Kafka commit/produce; `Redis::open` does not connect (not verified in `bliss-redis`; Go also builds the client without pinging). Apply: pipelined writes as above, no deletes, no commits.
Redis commands issued with `--apply`: per recipient `ZADD outbox:user:<id> <score_ms> <raw>`, `ZREMRANGEBYRANK outbox:user:<id> 0 -101`, `EXPIRE outbox:user:<id> 86400`.

### Claim verification
| Claim | Verdict |
|---|---|
| invalid base64 never writes an empty outbox entry | VERIFIED-IN-SOURCE (trace above) |
| dry-run default; apply semantics; exit codes | VERIFIED-IN-SOURCE |
| `-apply` flag form | VERIFIED (except `=true`) |
| `-topic` mistyped exits non-zero | VERIFIED-IN-SOURCE (broker behaviour NOT VERIFIED) |
| Redis commands | `ZADD`, `ZREMRANGEBYRANK 0 -101`, `EXPIRE 86400` per recipient |

---------------------------------------------------------------------------------------------------
