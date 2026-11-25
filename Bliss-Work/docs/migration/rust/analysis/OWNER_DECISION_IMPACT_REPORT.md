# OWNER_DECISION_IMPACT_REPORT

For each decision: affected functionality, implementation currently present, behaviour still missing, impact of each option, existing recommendation, and what cannot be concluded without approval. **No decision was made or assumed in this audit.**

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---
# Lead summary

* **Every decision is open.** No signed "Owner answer" exists in `OWNER_DECISIONS_REGISTER.md`, `owner-decisions.md`, `decisions/*`, or elsewhere.
* The rule used by the implementers (reproduce legacy behind a named boundary; add nothing the legacy lacks) is respected in source for D-01, D-02a/b, D-T1, D-I1–D-I10 (compile-time constants all `false`), D-C1.
* **Decision records that are now stale or wrong against the source** (the owner would decide on false premises): D-06 says no limiter was added in task-svc, but `task-svc/src/middleware.rs:19-33` ships one; D-I6 says only `DevKekProvider` exists in `bliss-crypto`, but `VaultTransitKekProvider` exists (`bliss-crypto/src/vault.rs:32-215`, wired in auth-svc and messaging-svc); billing/email/notification/messaging decision records still say NOT_STARTED; `Q-STICKY-AUTH` mis-describes the uncommitted `auth.py` change (type guard, not UUID validation; identical in both trees); `Q-TELEM` is answerable from git history (desktop sampler/ingest-token removed 2026-09-07, commit `10d17352`); the D-T1 packet's premise that recurrence maths is zone-independent in legacy **is true** (confirmed), so only DAYS/FIXED_TIME deadline resolution needs the resolver — but the messaging-svc series logic *is* zone-dependent.
* **New decisions the audit surfaced that are not in the register:** ops cutover plan for Python-shaped scripts/healthchecks; whether to disable CAPTCHA vs build/approve a renderer; one-hour grace skip semantics in task-svc schedule worker; superuser-role refusal vs billing staging; whether `bliss-db` migration runner must prepend `bypass_rls`; graph-gw formal approval; Kafka TLS property fix is an engineering defect, not a decision.

---


# PART B — OWNER DECISIONS AUDIT

## B.0 Are any decisions closed?
**No.** Read in full: `OWNER_DECISIONS_REGISTER.md` (83 lines), `owner-decisions.md` (67), `decisions/{D-01,D-02,BW2-03,D-06,D-T1,D-C1,D-I-integrations,region-bridge-disposition}.md`, `analysis/d01-d02-security-model.md` (structure + sections 0-1 read, remaining sections consulted for evidence), `graph-gw-retained-disposition.md`. Every "Owner answer" cell is empty or `_open_`: register `OWNER_DECISIONS_REGISTER.md:14-27` (D-01 … JWT aud), `:70-82` (Q-*); decision forms `D-01…md:158-168`, `D-02…md:143-152`, `BW2-03…md:118-126` have blank answer columns. The only non-empty answer cells are "confirm default"/"confirm"/"re-run gate"/"open (config question)" for D-05/D-07/D-08-09/D-03-04/aud — instructions, not answers. `grep -ri "Owner answer|owner answered|owner approved|owner confirmed|approved by"` across `docs/migration`, `docs/architecture/rust-target` and both STATUS files returned only column headers and "needs explicit owner answer" text. No signed line, no email/ticket reference, no handoff-snapshot record (handoff `08-OUTSTANDING-SOURCE-AND-OWNERSHIP-RISKS.md:21-22` lists D-01/D-02 as outstanding). Git: no commit touches an owner-answer. **All decisions below are genuinely open** (graph-gw "approval" = open per Q-GRAPHGW).

Staleness warning (applies to several rows): decision packets still say "billing-svc / email-worker / notification-svc / messaging-svc are NOT_STARTED" (e.g. `D-01…md` last section, `D-02…md`, `BW2-03…md`, `MASTER_TRACKER.md:107`, `MIGRATION_STATUS.md:45`); source now contains substantial unvalidated Rust for all of them (billing-svc 8,322 loc under `rust-services/billing-svc/src`). Status text in those packets is out of date; the code boundaries they describe do exist.

Convention: "Rust today" = verified in source; "never compiled/run" applies to all of it unless stated (evidence dirs are `phase0` (2026-11-17/18), doc-converter, sticky-relay, integrations-svc/differential).

---
## D-01 — billing tenant isolation (entry 2)
1. **Affected functionality:** billing-svc data-access policy: role grants, RLS policies, `org_id` on `credit_purchase_attempts`/`outbox`, billing rate limiting, system-scope use for Razorpay webhook resolution/renewal/reconciliation/outbox, auth-svc `X-Internal-Token` trust boundary, retention/org-delete.
2. **Rust today:** `billing-svc/src/store/mod.rs:1-30,73-78` — single choke point `Store::begin(Scope)`; `Scope::Org` -> `Db::begin(Tenant)` sets `app.org_id` (unread: "No billing table has a policy"); `Scope::System` -> `begin_system(CrossOrgWorker)` sets `app.bypass_rls` (unread). `require_forced_rls` deliberately NOT called (`main.rs:10`, `store/mod.rs:11`). Role guard: `bliss-db` refuses superuser/BYPASSRLS outside development (`crates/bliss-db/src/pool.rs:86`, `config.rs:34-40`) — **a new check legacy lacks**. System scope used at `webhook.rs:113`, `renewal.rs:274`, `reconciliation.rs:94,132,155,161,185,207`, readiness `store/mod.rs:153`. Per-statement D-01 class comments O/I/S/G (e.g. `store/catalog.rs:2`, `attempts.rs:2`, `outbox.rs:3`, `donations.rs:3`). **No RLS migration, no `org_id` column work, no billing `migrations/` dir in the Rust crate (ls shows none); no rate limiter** (`middleware.rs:11`: "none is added (D-01/D-06)"; grep for ratelimit in `billing-svc/src` = 0 hits). Internal routes: single `X-Internal-Token` compared via `bliss_internal_auth::matches` (`routes/internal.rs:30`), required non-empty in production (`config.rs:92-93`), org from URL — legacy contract preserved. Fail-fast policy `RearmOnReject` (`main.rs:103`).
   Legacy confirmation: 0 RLS in 10 migrations (`analysis/d01-d02…md` §0.1; `services/billing-svc/tests/integration/conftest.py:4-6`, `app/outbox_poller.py:43-44`).
3. **Still missing:** everything the decision selects — RLS/FORCE policies on the 9 org tables, `credit_purchase_attempts.org_id`, outbox classification, role split (owner vs runtime, migration owner), billing rate limits, signed-assertion or DB-operation alternative for internal routes, retention/org-delete policy, `require_forced_rls` startup gate.
4. **Impact per option:**
   - A (predicates only): zero extra Rust work; ~30 by-id/system statements stay unscoped (`analysis` §2.2) — one missed predicate = cross-org exposure; no DB backstop. Task = audit every I/S-class statement.
   - B (RLS + predicates): new migration + role provisioning + `FORCE RLS`; Python legacy cannot run against it (sets no GUC) so enable only at cutover; webhook/renewal/outbox must use a narrow system path; needs disposable-DB proof; changes `Store::begin` and I/S statements only (`store/mod.rs:15-19`).
   - C (signed risk acceptance): same code as A + named owner/expiry; documents residual risk.
   - Internal token: keep (needs explicit acceptance of "any holder acts on any org") / signed audience-scoped assertion (needs coordinated auth-svc change; `aud=billing-svc` — interacts with JWT `aud` row) / token + narrow DB operation.
   - Rate limiting: add vs not; requires owner numbers, key, store, outage behaviour (no invented limits).
5. **Existing recommendation:** B (RLS + mandatory predicates), non-owner/non-superuser/non-BYPASSRLS runtime role, no caller-settable bypass; keep internal token only with explicit acceptance, else signed audience-scoped assertion; require a limit for purchase/donation routes but owner supplies numbers (`decisions/D-01…md`; register `:25`).
6. **Cannot conclude without approval:** whether absence of RLS was intentional; that billing is "tenant-isolated"; production role model; whether limiter/ internal-token model is acceptable; cutover sequencing (two docs disagree on gate semantics: `owner-decisions.md` Q6). Billing staging compose uses a configurable bootstrap user (`PROD/docker-compose.billing-staging.yml:94`, default `billing_staging`) — whether that user is superuser was not determinable; see Q-BILLING-ROLE.

## D-02a — email-worker `email_consumed` / `mail_transport` (entry 4)
1. **Affected:** RLS/org column/grants/retention for the two worker tables; org-deletion and retention policy. `mail_transport.covered_envelopes` holds recipient email addresses.
2. **Rust today:** `email-worker/src/pg_store.rs:1-17` — legacy statements ported 1:1; "NO RLS policy, NO org column, NO schema change, NO tenant scope"; every statement in `begin_system(CrossOrgWorker)` (`pg_store.rs:33-36`, calls at 84,105,150,196,263,289). `ports.rs:42` documents the same. Ids bound as text + `::uuid` cast to reproduce legacy non-UUID failure. **SMTP transport is a hard startup refusal in the default build**: `mail.rs:228-231` "this build has no SMTP transport ... refusing to start"; `Cargo.toml:17-22` feature `smtp-lettre = []` (empty, `lettre` not added); `lettre` absent from `Cargo.lock`.
3. **Missing:** org attribution / RLS / retention / org-delete behaviour; separately (Q-LETTRE) actual mail sending.
4. **Impact:** (worker-only global state, recommended) none to code, add grants + retention; (redesign with trusted org on new rows) schema change + bounded policy for historical rows (cannot backfill); (application-only unhardened) least effort, only barrier is query correctness. Changing scope would change claim-before-org-check semantics (`D-02…md`; `worker.rs:23`).
5. **Recommendation:** classify as worker-only operational state, global dedup, narrow grants, defined short retention for `mail_transport`, no org backfill (`decisions/D-02…md` form rows 1-3).
6. **Cannot conclude:** that email data is tenant-isolated at DB level; retention duration; historical-row treatment. Note the packet's "NOT_STARTED" is stale.

## D-02b — notification-svc (entry 8)
1. **Affected:** RLS on `notifications`/`device_tokens`/`outbox`/`consumed_events`; cross-org recipient visibility; `device_tokens` global reassignment; org purge/retention.
2. **Rust today:** `notification-svc/src/access.rs:1-30,39-47` — `Access::User{org,user}` -> `Db::begin(Tenant.with_caller(user))` (sets `app.org_id`,`app.user_id`; unread); `Access::System` -> `begin_system(CrossOrgWorker)` for consumer/purge/outbox/readiness/retention/push token lookup (`prune.rs:71,81`, `push.rs:200,207`, `repo.rs:132`). User reads/marks keyed by `recipient_id` only (`repo.rs:70,181,196,205,214,231-243`), preserving cross-org read. `device_tokens` upsert rewrites `org_id,user_id,device_id` on token conflict (`repo.rs:352-358`) = legacy reassignment preserved. `require_forced_rls` not called (`access.rs:19`); role-bypass check present (`main.rs:85`). Guard options default (`ProbeAfterWindow`, label `go-http`, `main.rs:143-145`) — consistent with Go.
3. **Missing:** any policy migration; decision on device-token reassignment authorisation; org-delete/retention scope; org-keyed alternative.
4. **Impact:** preserve (recommended) = no behaviour change; org-keyed notifications would hide notifications after org switch (a legacy DB test asserts the opposite: `services/notification-svc/internal/httpapi/read_notification_db_test.go`) and need a data migration; forbidding token reassignment changes device re-registration semantics (a device moved between accounts would be rejected or require a narrow system op).
5. **Recommendation:** preserve recipient-owned cross-org access; if RLS, key to verified user not org; token reassignment = owner decides, and if kept, a narrowly authorised operation; purge/outbox/FCM cleanup as system ops.
6. **Cannot conclude:** whether cross-user token takeover is acceptable (a security-relevant property: any authenticated user presenting a known token string moves that device's pushes to themselves, preserved from legacy); DB-level isolation claims.

## BW2-03 — messaging authentication / crypto (entry 7)
1. **Affected:** promotion of the messaging JWT shim to production auth; refresh/reuse semantics; Go-vs-Rust crypto interop sign-off; 401 root cause.
2. **Rust today:** `messaging-svc/src/auth.rs:1-25` — "faithful shim over `bliss-auth`" for Go `jwtauth` contract: case-sensitive `Bearer ` prefix, all verification failures collapse to `401 {"error":"invalid token"}`, guard statuses `401/403/503`, `authdiag` log lines (no token). Explicitly marked BLOCKED (item 4) with unproven items: kid-less tokens, algorithm set, `exp:0`, 30 s skew vs Go `jwx`. Crypto: `messaging-svc/src/crypto_boundary.rs:31-65` uses `bliss-crypto` incl. `VaultTransitKekProvider`; `bliss-crypto` = AES-256-GCM envelope, org-id AAD. Evidence: `evidence/phase0/crypto-interop.txt` (2026-11-17): Rust <-> **Python** `Cryptor` only (198 ciphertexts/3 KEKs, 1746 Rust items, 0 mismatches). **No Go<->Rust evidence**: Go interop test `services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go` exists but no execution log; no Rust test consumes Go vectors (grep of `messaging-svc`,`bliss-crypto` for `crypto_interop_vectors`/`testdata` = none). The Vault provider (`crates/bliss-crypto/src/vault.rs`) is not covered by that evidence (dev KEK only, as far as the log shows).
3. **Missing:** 401 classification (needs production log correlation — not code); three-way Go/Rust/Python corpus; Vault Transit tests; messaging cutover sign-off; equivalence proof Go `jwx` vs PyJWT-semantics verifier.
4. **Impact:** treat 401 as JWT/client-path (recommended) = no crypto change; changing refresh rotation/grace before reproduction weakens reuse detection; changing envelope risks unreadable history; accept residual risk of porting auth before 401 classified vs hold auth port.
5. **Recommendation:** accept investigation framing, forbid refresh changes until reproduced, confirm envelope/AAD/key-version contract, hold auth part, proceed with crypto/storage, approve request-id-correlated capture (no tokens).
6. **Cannot conclude:** that messaging 401s are not crypto; that Go-written ciphertext decrypts in Rust and vice versa; that the Rust verifier accepts/rejects the same token set as Go.

## D-06 — rate-limit bucket compatibility (entries 1, 6, 8, 11, 12, 13)
1. **Affected:** exact bucket sharing with running Python (slowapi) replicas during mixed rollout; per-route budgets; `X-RateLimit-*` headers; fail-closed export.
2. **Rust today (source differs from the packet):** `D-06-task-svc-rate-limits.md` and `task-svc/src/availability.rs:13` say "task-svc has no limiter". **Contradicted:** `task-svc/src/middleware.rs:19-33` documents and `app.rs:25,93` wires `RateLimiter` (fixed-window Redis `INCR` `<key>:<minute>`), default 600/min, `GET /tasks/export` 15/min (`export.rs:15-16`), hide/unhide 60/min, key `user:<id>` else hop-skipped IP, 429 body + `Retry-After: 60`, `X-RateLimit-*` on limited routes, Redis failure fails open, in-process fallback. Assumption flagged `middleware.rs:31-32` (a route-limited route is not also charged to the default bucket; slowapi source not in repo). Other limiters: sticky-svc (`middleware.rs:139`), integrations-svc (`middleware.rs`), auth-svc (`ratelimit.rs`, `middleware.rs:286-288`), telemetry-svc (`ratelimit.rs`); notification-svc/messaging-svc keep Go limiter semantics (not audited here); billing none. None share slowapi key text.
3. **Missing:** bucket sharing (option B needs legacy-image Redis key capture — not done); owner-approved numbers; fail-closed export; confirmation of header contract; the stale doc text.
4. **Impact:** A = effective limit up to 2x during mixed rollout; B = exact sharing, couples to `limits` library internals, requires disposable Redis capture; C = temporary stricter Rust budgets on export/hide routes (owner supplies numbers). Fail-closed export changes availability under Redis outage.
5. **Recommendation:** C for the three task-svc per-route budgets, A elsewhere; fail-open as legacy unless export must fail closed; per-user else hop-skipped IP, `TRUSTED_PROXY_HOPS=1`.
6. **Cannot conclude:** that rollout limits are safe/identical; the slowapi default-bucket accounting; whether upstream (Caddy/nginx) limits are relied upon for billing.

## D-T1 — time-zone / DST library (entries 12 task-svc, 13 telemetry-svc, also 7 messaging-svc)
1. **Affected:** `resolve_deadline` (RELATIVE+DAYS, FIXED_TIME), recurrence `next_run` DAILY/WEEKLY/MONTHLY, creation of scheduled/recurring tasks, schedule worker; messaging recurring meetings/series; telemetry non-UTC `ROLLUP_TIMEZONE`.
2. **Rust today:** `task-svc/src/deadline_rules.rs:56-79` trait `TimeZoneResolver` + `UnconfiguredResolver` (every method returns `ZoneError::Unavailable`); wired at `task-svc/src/main.rs:113` (`Arc::new(UnconfiguredResolver)`). Behaviour: create/validate with a deadline rule -> **HTTP 501** "recurring deadline rules are not available in this service yet (owner decision D-T1...)" (`deferred.rs:538-543`, `create.rs:20,273,551,1008-1015` test); no UTC/fixed-offset stand-in (`deferred.rs:10-11`). Schedule worker: occurrences needing a zone "fail, roll back and park" (`schedule_worker.rs:15`, `:342`). messaging-svc: `main.rs:164-167` logs "recurring meetings are disabled" when `!store.zones.is_configured()`; recurring meeting requests answer 501/`NotImplemented` (`store/calls_meetings.rs:95`, `calls_api.rs:933`, `recurrence.rs:41`), TopUpDueSeries skipped (`calls_sweeper.rs:13,52`). telemetry-svc: any non-UTC `ROLLUP_TIMEZONE` => startup error (`config.rs:158-164`, test `:480-481`); only `UtcZone`/`FixedZone` (`reconcile.rs:393-416`). No tz crate (`jiff`, `chrono-tz`, `time`) in `Cargo.lock`.
3. **Missing:** the IANA/fold=0 resolver implementation, differential vs real `zoneinfo`, tz-data source choice; production `ROLLUP_TIMEZONE` value (unknown; not read).
4. **Impact:** A `jiff` = new crate + licence/advisory gate + differential suite over every zone/transition (gap resolves forward, ambiguity -> first occurrence); B `chrono-tz` = ties to D-C1/`chrono`; C PostgreSQL `AT TIME ZONE` = no crate but second-occurrence default needs correction layer + host tz-db version drift. Whichever: needs a dev host (`Cargo.lock` cannot be hand-edited with checksums).
5. **Recommendation:** A (`jiff`) with full zoneinfo differential; confirm `fold=0` is the contract; C acceptable only if a new dependency is refused.
6. **Cannot conclude:** that scheduled/recurring task and meeting behaviour is ported; that task-svc can serve the full legacy create contract; that telemetry-svc can start if production's `ROLLUP_TIMEZONE != UTC` (owner must state the value).

## D-C1 — `chrono` vs supply-chain gate (entries 6, 12, 13)
1. **Affected:** `deny.toml`/`tools/dev/audit.sh` policy wording; any calendar maths beyond PostgreSQL casts.
2. **Rust today:** `chrono` 0.4.45 in lock (`Cargo.lock:594`); direct dependents `integrations-svc/Cargo.toml`, `telemetry-svc/Cargo.toml` (grep `^chrono`), **not** task-svc/messaging-svc. `deny.toml:13` ignore reason still says "only through rskafka"; `tools/dev/audit.sh:16-23` fails unless the only dependent is `rskafka` => the gate as written fails on this tree (cannot be run: needs cargo). `time`/`jiff`/`chrono-tz` absent. Packet matches source.
3. **Missing:** policy decision; amended `deny.toml`/`audit.sh`; gate re-run.
4. **Impact:** A keep chrono + amend policy (no code change); B replace with `time`/`jiff` (new crate, change in two services, differential re-run on timestamp formatting); C hand-roll UTC formatting (no dependency, more code to verify).
5. **Recommendation:** A now; B together with D-T1 A.
6. **Cannot conclude:** supply-chain gate status ("green") — it is red-by-construction until amended and re-run (NOT VERIFIED — REQUIRES ISOLATED VALIDATION).

## D-I1 … D-I10 — integrations-svc accepted differences (entry 6)
General: `integrations-svc/src/legacy_exact.rs:1-25` — three compile-time `const bool`s, all `false`; no env var/flag. Evidence: `evidence/integrations-svc/differential/` (live legacy vs Rust; mock providers; per `integrations-svc-migration.md`/tracker row 111: 215 steps, 210 identical, 26 accepted, 0 unexpected) — differential covers the source revision of that date; later source edits are not covered (see UNVALIDATED_SOURCE_CHANGES.md).
| ID | Rust today (path:line) | Legacy | Switch | Missing | Impact of options | Recommendation (doc) | Cannot conclude |
|---|---|---|---|---|---|---|---|
| D-I1 non-UUID id on DELETE | 404 `connection not found`; switch `D_I1_NON_UUID_CONNECTION_ID_IS_500=false` (`legacy_exact.rs:15`), used `app.rs:867` | 500 (bad bind) w/o security headers | const | owner choice only | accept = no 5xx on junk input; reproduce = reintroduces authenticated-reachable 5xx, still not byte-identical (headers) | accept Rust | whether any client keys on 500 |
| D-I2 `Retry-After` on 2xx | only on 429; `D_I2_RETRY_AFTER_ON_SUCCESS=false` (`legacy_exact.rs:20`), `middleware.rs:156` | slowapi stamps on all | const | — | accept = noise removed; reproduce = header present, value approximate | accept | any client reads it on 2xx |
| D-I3 refresh completion order | JoinSet under Semaphore(5) (`refresh.rs`) | gather | none | — | no observable effect | accept | none |
| D-I4 health while Redis down | 200 (fail-open) | 500 on `/healthz`,`/readyz` | none | — | accept avoids orchestrator restarts on Redis blip | accept | prior orchestrator reliance |
| D-I5 invalid Content-Length | hyper empty 400 | uvicorn text 400 | none | — | body text only | accept | — |
| D-I6 `DATA_KEK_PROVIDER=kms` | hard startup refusal `integrations-svc/src/config.rs:117-123` ("not implemented ... owner decision D-03"); prod validation still accepts `dev`/`kms` (`:102`) | supports dev+kms (Vault Transit) | none | KMS wiring | if prod uses kms the service cannot run (must stay Python); a silent wrong-key decrypt is avoided | answer D-03 first | the production KEK provider (unread). **Doc staleness:** `D-I-integrations.md` says "needs a KmsKekProvider in shared bliss-crypto"; source now has `crates/bliss-crypto/src/vault.rs` (`VaultTransitKekProvider`, exported `lib.rs:39`) already used by auth-svc (`auth-svc/src/state.rs:56`) and messaging-svc (`messaging-svc/src/crypto_boundary.rs:31-65`); integrations-svc simply does not use it. Vault provider has no execution evidence. |
| D-I7 invalid UUID claim | 401 `missing claims`; `D_I7_INVALID_CLAIM_UUID_IS_500=false` (`legacy_exact.rs:24`), `app.rs:271` | DB error 500 | const | — | accept = clean 401, reachable only with a validly-signed odd token | accept | — |
| D-I8 Kafka headers/tracing | `trace.rs` env-gated `traceparent` (OTel off => none); no OTel crate in `Cargo.lock` | traceparent only when OTel on (off in prod) | env `OTEL_EXPORTER_OTLP_ENDPOINT` | OTel (see Q-OTEL) | accept = orphan trace ids if enabled | accept; decide OTel workspace-wide | tracing parity |
| D-I9 `auth.events` offset reset | `earliest`; `workers.rs:277-280` `ORG_CONSUMER_LEGACY_OFFSET_RESET=false` | `latest` | const | — | accept = replay of historical `org.deleted` on a NEW group (idempotent purge, stronger erasure); reproduce = skip pre-start deletions | accept `earliest` | whether prod group has committed offsets (unread) |
| D-I10 webhook receiver | none (404) | none (removed in `7add122b`) | n/a | new work only if wanted | build = new product surface | accept | whether inbound webhooks are wanted |
Cannot conclude overall: integrations parity against real providers (mocked only); image rebuild after latest source (tracker row 111).

## Region-bridge — migrate or retire (entry 9)
1. **Affected:** the entire entry; NATS mesh/gateway exposure, credentials/ACLs, monitoring, topic ownership; interacts with auth-svc routing package.
2. **Rust today:** nothing (Part A). Adjacent: auth-svc Rust routing consumer + capacity reporter exist (`auth-svc/src/routing_workers.rs`, `main.rs:126-132`). `bliss-kafka` could support the Kafka legs (`crates/bliss-kafka/src/{consumer,producer,partitioner}.rs`); NATS leg impossible without a new crate.
3. **Missing:** everything; NATS JetStream client dependency + review; two-cluster Kafka+JetStream acceptance environment.
4. **Impact:** Migrate (if mesh active) = new Rust NATS dependency, byte-identical stream/consumer configs (`CreateOrUpdateStream` updates in place), loop prevention + dedupe contracts, cutover region-wide with Go kept for rollback (cannot run both). Retire (if no use/plans) = removal of profile/overlay, gateway exposure, credentials, monitoring, `routing.events.v1`/`region-bridge-dlq` topic cleanup, and a decision on auth-svc multi-site features; irreversible before verifying consumers could strand routing updates. Evidence incomplete = keep Go, gate open.
5. **Recommendation:** do not retire and do not port until owner verifies active use (regions, peer/gateway config, task counts, consumer-group offsets, `routing.events.v1` throughput). Never widen beyond routing-directory data.
6. **Cannot conclude:** whether any production region runs the bridge; whether a second site is planned. Repository evidence (Part A) says "not in the audited prod stack" only.

## D-05 — authz fail-fast window default (all services using `bliss-authz`)
1. Affected: behaviour after a Redis failure: 1 s "degraded" window (503 for strict callers).
2. Rust today: enum `FailFastPolicy {ProbeAfterWindow (Go, default), RearmOnReject (Python)}` `crates/bliss-authz/src/lib.rs:120-131`, default `lib.rs:158`, rearm logic `:460`. `RearmOnReject` set by Python-replacing services: auth-svc `main.rs:69`, sticky-svc `main.rs:78`, task-svc `main.rs:85`, telemetry-svc `main.rs:169`, billing-svc `main.rs:103`, integrations-svc `main.rs:87`. Go-replacing services use default: messaging `auth.rs:13`, notification `main.rs:143-145`, ws-gateway `bin/ws-gateway.rs:1316`. Matches the register's claim.
3. Missing: owner confirmation only. 4. Impact: Python's policy keeps strict callers on 503 under steady traffic even after Redis recovers (documented at `lib.rs:127-129`); Go policy recovers. Default never admits a request Python refuses. 5. Recommendation: confirm default. 6. Cannot conclude: whether mixed-fleet 503 stickiness is acceptable.

## D-07 — `av` as integral float
Rust: `bliss-authz/src/lib.rs:414-417` accepts only integer `av >= 1` (floats like `2.0` => `missing_av`/stale) = Python behaviour. Go accepts. Auth-svc mints integers (`auth-svc-migration.md:11` DOC-ONLY) so impact moot for minted tokens. Missing: confirmation. Cannot conclude: whether any non-auth-svc issuer/test tokens use floats.

## D-08 / D-09 — chrono advisory status; BSL-1.0
D-08: see D-C1 (`deny.toml:13`, `audit.sh:16-23` stale; client is `rdkafka`, not `rskafka`). D-09: `deny.toml:27` `"BSL-1.0"` allow-listed. Missing: gate re-run on a dev host (needs cargo) — NOT VERIFIED. Impact: none known beyond gate status. Cannot conclude: supply-chain gate pass/fail.

## D-03 / D-04 — KEK backend; audit-role provisioning
D-03: Rust: auth-svc supports `kms`/vault-transit (`state.rs:56`), messaging supports Vault (`crypto_boundary.rs:9-10,31-65`); integrations-svc refuses non-`dev` (`config.rs:117-123`). Production value is in `.env.prod`/environment — not read; unknown. Aws-kms/gcp-kms fail closed (`crypto_boundary.rs:9-10`) like Go. D-04: `PROD/scripts/provision-audit-roles.sql` exists (read-only check of whether applied needs DB access: not done). Cannot conclude either; both are configuration questions the owner answers, not code.

## JWT `aud` policy
Rust: `bliss-auth/src/jwt.rs:134,177-179` — "decoder expects no audience, so any truthy `aud` is refused" (PyJWT parity); auth-svc mints no `aud` (`auth-svc/src/keys.rs:4,280`); billing doc `auth.rs:4` "No audience is checked". Legacy: Python verifiers call `jwt.decode(..., issuer=..., options={"require": [...]})` with no `audience=` (`services/auth-svc/app/security/auth_dep.py:121-127`, similarly billing/integrations/sticky `auth.py:87,114,110`); Go verifiers call `jwt.ParseString(..., WithIssuer, WithAcceptableSkew(30s))` with no audience option (`services/shared/jwtauth/jwtauth.go:82-87`; `services/ws-gateway/internal/auth/auth.go:118-124`). That PyJWT rejects an unexpected `aud` and Go jwx ignores it is library behaviour not verifiable in-repo (NOT VERIFIED). Consequence: Rust applies the Python rule to Go-replacing services (messaging, ws-gateway, notification-svc) too — differs only if a token ever carries `aud`; also Rust requires `sub`/`exp`/`iat` for all, while Go jwtauth requires only `exp` (`jwtauth.go:87`) — see BW2-03 unproven list. Missing: owner decision whether `aud` is validated at all (billing's signed-assertion option needs `aud=billing-svc`). Cannot conclude: final claim set per verifier.

## Q-* items (all open; "continues without" verified where noted)
| ID | Rust today (verified) | Missing / impact | Cannot conclude |
|---|---|---|---|
| Q-PART partitioner | `bliss-kafka` default = kafka-go `Hash` FNV-1a (`crates/bliss-kafka/src/lib.rs:5-8`, `producer.rs:71`); `Partitioner::Murmur2` explicitly set at: task-svc `main.rs:175`, billing `main.rs:136`, integrations `workers.rs:83`, sticky `workers.rs:232`, email-worker `dlq.rs:100`, auth-svc `events.rs:159`; outbox-worker takes the choice as a parameter (`bliss-outbox-worker/src/lib.rs:79`). Go-replacing services default FNV. Real-broker evidence `evidence/phase0/kafka-broker-tests.txt` (2026-11-18, Kafka 3.9 KRaft, PLAINTEXT+SASL) includes `plaintext_publish_lands_on_the_kafka_go_partition_in_order`, but contains no mention of rdkafka/rskafka and nothing for the Murmur2 path; evidence predates the D-10 rdkafka switch per `owner-decisions.md` D-10 ("must be rerun") | `IDEMPOTENT_WRITE` ACL and real-broker check for each producer; wrong partitioner = key re-ordering across partitions during mixed fleets | per-producer partition parity |
| Q-DBPOOL | auth-svc service-local `sqlx::PgPool`s for telemetrydb/billingdb admin reads (`auth-svc/src/adminsrc.rs:5,24-25,69-70`), READ ONLY tx, telemetry sets `app.bypass_rls` (`:11,183`) | choice between local pools and a `bliss-db` multi-db read-only pool | isolation claims for admin reads |
| Q-RLS-WIDEN | messaging uses a **second system-scope transaction** after commit for end-call/clear-lobby (`messaging-svc/src/store/calls_write.rs:9-12`, `calls.rs:8`); auth-svc uses explicit bypass txns (`dbx.rs:3-7`, `mfa.rs:183`) | crash between the two transactions leaves a LIVE call that sweepers end (`calls_write.rs:11-12`); widening needs `bliss-db` change | atomicity parity with Go |
| Q-LETTRE | no `lettre` in lock; `smtp-lettre = []` (`email-worker/Cargo.toml:22`); startup refusal `mail.rs:228-231` | no mail can be sent until approved + lock regenerated on a dev host | email delivery |
| Q-CAPTCHA | `GET /auth/captcha` not ported: `auth-svc/src/lib.rs:28`, `captcha.rs:9`; only the rate-limit rule exists (`ratelimit.rs:62`); no raster/font crate | captcha image; `deunicode` for slugs (ASCII-only slugs) | signup/login flows that require CAPTCHA |
| Q-OTEL | no `opentelemetry*` package in `Cargo.lock` (grep empty); traceparent only via env gate (D-I8) | cross-service tracing absent workspace-wide | trace parity |
| Q-S3 | messaging `config.rs:9-12,267-275`: `MEDIA_BACKEND=s3` and recordings are refused with explicit message | no S3 media, no LiveKit egress/recordings | media parity |
| Q-TELEM | telemetry modules absent in legacy tree (DOC-ONLY; not re-verified here) | question whether prod image comes from other source | telemetry route parity beyond the 12 routes |
| Q-STICKY-AUTH | **Register premise contradicted:** work-copy `services/sticky-svc/app/auth.py` sha256 `5d7c9845...` is **identical** to the production checkout file and to handoff `SHA256SUMS.txt:1758`; both contain the uncommitted +2 lines (`isinstance(sub,str)`/`isinstance(org_id,str)` -> 401 `missing claims`, `PROD git diff` / handoff `LEGACY_sticky-svc_auth.py_working-tree-vs-HEAD.patch`). That change is a **type** check, not UUID validation; a non-UUID string still reaches the DB in legacy. Rust `sticky-svc/src/app.rs:533,537` returns 401 `missing claims` for non-UUID | question is narrower than registered | which behaviour is the contract for non-UUID strings |
| Q-BILLING-ROLE | `bliss-db` refuses superuser/BYPASSRLS roles outside development (`pool.rs:86`); billing staging user defaults `billing_staging` (`docker-compose.billing-staging.yml:94`); whether that is a superuser (bootstrap) not determined by me (the analysis says it is) | staging cannot prove RLS behaviour; may need non-superuser role or named override | production role attributes |
| Q-LEGACY-FLAWS | email DLQ deny-list leak, non-UUID eventId partition wedge, swallowed DLQ failure, telemetry org-purge omissions, auth `list_users` decrypt misuse: reproduced as legacy (e.g. `pg_store.rs` UUID text-bind keeps the wedge) | owner choice keep vs fix | data-protection posture (erasure completeness for telemetry) |
| Q-BACKFILL | `tools/` has dev, golden-capture, loadgen, parity-runner, response-diff only — no backfill-threads port | none unless tool needed | whether legacy tool is still needed |
| Q-OPENAPI | `/docs`,`/redoc`,`/openapi.json` served only outside prod in sticky-svc (`sticky-svc/src/docs.rs:1-2`); others 404; legacy billing/task/sticky/integrations expose them non-prod (`app/main.py` docs_url lines) | non-prod dev tooling only | — |
| Q-GRAPHGW | see entry 5 | — | approval |

## B.2 Cross-cutting observations
- Decision-driven code boundaries exist and are consistent with the register (billing `Store::begin`, notification `Access`, email `PgStore`, task/messaging `TimeZoneResolver`, integrations `legacy_exact`), i.e. flipping an answer is localized — but none of this code has been compiled or executed in this environment (all headers carry "written without a compiler").
- Stale documentation contradicting source: (a) D-06 packet / `task-svc/src/availability.rs:13` say no task limiter (source has one); (b) D-I6 says KMS provider absent from `bliss-crypto` (it exists); (c) D-01/D-02/BW2-03 "NOT_STARTED" status lines and `MASTER_TRACKER.md:106-107`, `MIGRATION_STATUS.md:45`; (d) register Q-STICKY-AUTH premise.
- Nothing reviewed decides, and nothing here recommends a different option than the existing recommendation; no owner answer to infer from.

## Audit limitations
Read-only; no compilation or execution; `analysis/d01-d02-security-model.md` read selectively (sections 0-1 fully); legacy library behaviours (PyJWT audience, jwx aud handling, slowapi keys, kafka-go hash) not verifiable from repo and flagged where relied on; production `.env.prod`, running containers, Kafka offsets and DB role attributes were deliberately not inspected.


# Per-entry owner-decision notes

## Entry 1 — auth-svc

### Owner decisions touching this entry
- D-06 (open): sensitive limiter exact; default 120/min own keys; impact = mixed-rollout 2x ceiling, missing `Retry-After` on 2xx / different `X-RateLimit-Reset` value. Needs A/B/C choice.
- D-07 (confirm): `av` minted as integer only; verifiers (shared `bliss-authz`) reject `2.0`. Nothing missing.
- D-04 (open, config): `audit_append()` is the only write path; whether `provision-audit-roles.sql` ran in prod decides whether direct INSERT is still possible. Not determinable here.
- BW2-03 (open): auth contract ported unchanged (claims, kid, no aud, envelope encryption via `bliss-crypto`); no cutover sign-off.
- D-C1 (open): no date-time crate; timestamps formatted/compared in PostgreSQL (`dbx.rs`) — works only if the SQL renderings (`isoformat`, `iso_z`) match Python byte-for-byte; untested.
- D-10 / Kafka-client ADR deviation (memory note): auth-svc consumer + producer use `rdkafka` (librdkafka) via `bliss-kafka`; blocks cutover of consumers until ruled on.
- New decisions needed (not in register): (1) CAPTCHA renderer (choose crates: `image`/`png` + `ab_glyph`, or keep CAPTCHA on a legacy sidecar, or approve disabling), (2) ops-script/healthcheck cutover plan (F-auth-03), (3) org-slug transliteration (`deunicode`, doc diff #3), (4) acceptance of `EmailStr` rejection-text approximation.


## Entry 2 — billing-svc

### Owner decisions touching this entry
* D-01 (open): implemented now = legacy behaviour with a localized `store/` boundary; missing = RLS/FORCE RLS, `org_id` on `credit_purchase_attempts`, outbox event classification, rate limiting, signed internal assertion, role split. Impact: Rust billing is not a security improvement over legacy and adds a startup refusal (F-02).
* Related owner questions not decided: D-01 q7 (internal token trust boundary), q4 (limiter numbers), retention exception.


## Entry 3 — Entry #3 doc-converter (Python, stdlib http.server)

### Owner decisions touching this entry
None open. Open validation items: zip differential/fuzz, canary tests, large-file performance, CI run.


## Entry 4 — email-worker

### Owner decisions touching this entry
D-02a (open): implemented = legacy global-key behaviour; missing = any RLS/org column/grant redesign, retention/org-delete policy. Open questions in `REQUESTS.md:62-70` (DLQ content allow-list, non-UUID wedge, privileged role, sslmode). Decision to add `lettre` (new dependency, cargo-deny review) is a prerequisite not recorded as an owner decision. Impact: email-worker cannot replace legacy regardless of D-02a.


## Entry 5 — graph-gw (Node/TypeScript, retained)

### Owner decisions touching this entry
Q-GRAPHGW only (signed approval to retain). Without it: retained as-is, no work blocked. Cannot conclude "approved".


## Entry 6 — Entry #6 integrations-svc (Python/FastAPI)

### Owner decisions touching this entry
D-I1..D-I10 all open (recommendations: accept Rust for I1-I5, I7, I8, I10; I6 depends on D-03; I9 owner choice). D-03 (production KEK backend) open. D-06 open. D-C1 chrono policy open (chrono used in finish.rs for the cookie expiry).


## Entry 7 — messaging-svc

### Owner decisions touching this entry

| Decision | Implemented now | Missing / impact |
|---|---|---|
| BW2-03 (auth/crypto, OPEN) | Verifier and ciphertext envelope ported as-is behind `auth.rs` / `crypto_boundary.rs`; temporary `authdiag` logging kept | 401 root cause unproven, jwx-vs-PyJWT equivalence unproven, no Go<->Rust<->Python corpus run for this service, mixed-fleet lock-key divergence; blocks promoting messaging auth/cutover |
| D-T1 / D-C1 (time zones, chrono) | Recurrence engine written against a trait; no implementation or wiring | recurring meetings/series edit/top-up dead (F-MSG-01). The register's D-T1 row does not list messaging-svc as affected and option C semantics conflict with fold=0 first-occurrence |
| Q-RLS-WIDEN | Two-transaction workaround | consistency/security residue (F-MSG-09); needs `bliss-db` scoped widening or acceptance |
| Q-S3 (S3 + LiveKit-egress clients) | Refused at boot | S3 media and all recordings unavailable on Rust (F-MSG-02) |
| Q-BACKFILL | `backfill-threads` port is encryption-aware | owner to decide retirement; tool differs from Go by design (reads `MESSAGING_DATABASE_URL`) |
| Q-BILLING-ROLE class (privileged-role refusal) | `Refuse` outside development | production `messaging_user` BYPASSRLS status unverified; boot could refuse |
| D-06 (rate limits) | not applicable (token bucket, not slowapi) | shared Redis limiter request (`bliss-redis` EVAL) is still open (REQUESTS.md request 1) |


## Entry 8 — notification-svc

### Owner decisions touching this entry
D-02b (open): implemented = legacy semantics behind `access.rs`/`repo.rs`; missing = any RLS policy, decision on cross-org visibility, token reassignment authorisation (if it must stay it needs a narrow operation), retention/org-delete scope per table. Impact: no security improvement; HTTP tenant scope is cosmetic until policies exist.


## Entry 9 — region-bridge (Go, no Rust)

### Owner decisions touching this entry
Region-bridge migrate-or-retire (see Part B). Without it: nothing may be ported or retired. No other service depends on it (auth-svc's routing consumer is optional).


## Entry 10 — Entry #10 sticky-relay (Go to Rust)

### Owner decisions touching this entry
D-10 (rdkafka unification) resolved in source; consequence: rerun parity (not done). No other.


## Entry 11 — Entry #11 sticky-svc (Python/FastAPI)

### Owner decisions touching this entry
D-06 (rate-limit buckets) open; D-I7-class invalid UUID claim (REQUESTS.md Q4) open; tracing/OTel workspace decision open. Implemented now: legacy-like behaviour behind no switch. Missing: decision on 401-vs-500 for non-UUID claims.


## Entry 12 — task-svc

### Owner decisions touching this entry
* **D-T1 (time zones)** — open. Implemented now: SCHEDULED creation, RECURRING without deadline rule, worker for RELATIVE minutes/hours, calendar maths (UTC). Missing: any recurrence deadline on create (501), DAYS/FIXED_TIME resolution in the worker. Impact: F-task-01/02 (feature loss; possible silent occurrence loss if Python-created rule rows exist).
* **D-06 (rate-limit compat)** — open; limiter shipped at legacy numbers (F-task-04). Impact: up to 2x per-caller budget in a mixed rollout, `/tasks/export` (5000-row decrypt) most relevant.
* **D-C1 (chrono)** — open; `calendar.rs` hand-written date arithmetic stands in (720 lines, own unit tests, never run).
* Not on the register but relevant: DATA_KEK_PROVIDER=kms refusal (Q for owner), outbox plaintext purge (F-task-08).


## Entry 13 — telemetry-svc

### Owner decisions touching this entry
* **D-06** open: limiter shipped at legacy numbers (above). **D-C1** open: chrono used directly in 27 places; `audit.sh`/`deny.toml` gate wording stale, CI audit step expected to fail. **D-T1** open: only affects `ROLLUP_TIMEZONE != UTC` (service refuses to start; production value unknown). **Q-TELEM**: answered by the repo itself (feature removed 2026-09-07); the owner should confirm and retire `otel-collector.yaml` activity pipeline, `ingest_tokens`, orphan tests. **Q-LEGACY-FLAWS** (purge omissions): should be decided before cutover because it is a retention/erasure issue (F-telem-01). **Q-OTEL**: tracing spans not exported. No decision currently blocks any of the 10 live routes except D-T1 for non-UTC deployments.


## Entry 14 — ws-gateway

### Owner decisions touching this entry
Not read in full (OWNER_DECISIONS_REGISTER.md not opened); items surfaced by the source that need an owner decision: remove production refusal (`bin:1269`), whether refusing to boot without a push signing key when advertising an address is acceptable (F-ws-05), Redis Cluster client (D-I?/REQUESTS.md #2), OTel (D-I8 per docs), HTTP timeouts/recoverer design. Impact: none can be closed by source reading; gateway stays non-deployable until compile + differential + these.

---------------------------------------------------------------------------------------------------


## Entry 15 — delivery-svc

### Owner decisions
Cluster client, OTel (D-I8), Kafka consumer knob for `max.poll.interval.ms` (REQUESTS.md #1), `is_rejected` classification (REQUESTS.md #3). Impact: dual-run with Go delivery-svc remains unproven (byte-compat claim #4 never executed); until then run Rust in a separate consumer group/Redis namespace only.

---------------------------------------------------------------------------------------------------
