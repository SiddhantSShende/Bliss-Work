# MASTER MIGRATION AUDIT — BlissWork Go/Python → Rust

Audit date: 2026-11-24 (UTC). Mode: **analysis only** — no source, manifest, lock, migration, Dockerfile, workflow or tracker was modified; nothing was built, run, started, connected to or committed. Reports are the only files written (this directory).

## 1. Verdict

# PARTIALLY SUCCESSFUL — and the migration **cannot honestly be called successful**

"Partially successful" refers only to *source authoring*. The success criterion in the audit brief — all intended conversions complete, with functional, architectural, security and operational parity — is **not met**.

Why, in order of weight:

1. **Nothing in the Rust workspace can be built as it stands.** The working-copy `rust-services/Cargo.lock` is structurally corrupt: 23 duplicated `(name, version)` package entries and ≥15 distinct dependency references (58 occurrences by the build auditor's count) that resolve to no package (`base64 0.22.1`, `getrandom 0.3.4`, `nix 0.30.1`, `syn 2.0.119`, `thiserror 1.0.69`, …), while member manifests still require the old majors (`base64 "0.22"`, `getrandom "0.3"`, `nix "0.30"`). It was edited after the freeze (mtime 2026-11-23 09:33:22Z; sha256 `aca12a66…` vs frozen `fde785e2…`, which parses clean). I re-ran a parse of this file myself and reproduced the duplicates and dangling references. Every `--locked` build (CI and all 12 Dockerfiles) is expected to fail. *Static finding — `NOT VERIFIED — REQUIRES ISOLATED VALIDATION` with cargo.*
2. **No Rust code written in the 2026-11-23 implementation phase has ever been compiled, linted, or executed** (≈467 `.rs` files, ≈147k lines of Rust in the workspace: 127k in services, 16k in shared crates, 4k in tools; the project's own matrix says the same). The only executed evidence (2026-11-17/18) covers shared crates, doc-converter, sticky-relay and an integrations-svc differential against mock providers, and predates later edits to shared crates (`bliss-kafka`, `bliss-redis`, `bliss-outbox-worker`).
3. **Required functionality is missing or refused in 5 services** (not owner-blocked in every case): auth-svc has no `GET /auth/captcha` (login/sign-up fail with `CAPTCHA_ENABLED` default true); email-worker cannot send mail (`lettre` is in neither `Cargo.toml` nor `Cargo.lock`; the binary refuses to start); messaging-svc recurring meetings/series edit/top-up return 501 and recordings/S3 are boot refusals with 4 routes absent; task-svc `recurrence.deadline` returns 501 (no `TimeZoneResolver` implementation is wired); integrations-svc refuses `DATA_KEK_PROVIDER=kms`.
4. **A shared Kafka TLS defect**: `bliss-kafka/src/security.rs:148` sets `ssl.minimum.tls.version`, which is **not** a librdkafka 2.12.1 property (I confirmed it is absent from the bundled `CONFIGURATION.md`); any producer/consumer configured with a CA location should fail to be created.
5. **Both `PARITY_VALIDATED` labels (doc-converter, sticky-relay) do not hold for the current revision** (evidence is dated 11-17/18, records no source hashes; sticky-relay's shared `bliss-kafka` producer was rewritten after).
6. **Open owner decisions block cutover for 8 entries** (D-01, D-02a/b, BW2-03, D-06, D-T1, D-C1, D-I1–D-I10, region-bridge). None has a signed answer. graph-gw's "approved retention" is in fact an unsigned recommendation (ADR-16 `Status: PROPOSED`).
7. **Zero differential parity** exists for 11 of the 14 Rust-bound entries, zero Kafka broker evidence for Murmur2 or for the current rdkafka producer, zero OpenTelemetry anywhere, CI has never run (and would fail on lock, clippy `expect`, supply-chain gate).

What *is* real progress: all 14 Rust-bound entries have written source with real handler bodies (no stub crates), 12 service Dockerfiles exist, 29 workspace members all resolve to directories, every `mod` declaration has a file (381 checked, 0 missing), every workspace dependency/feature reference is defined, the owner-decision packets are thorough, and the per-service docs are unusually honest about gaps.

## 2. Source revisions and limitations (audit provenance)

| Item | Value |
|---|---|
| Audit target (latest Rust source) | `/home/blisswork/work/rust-migration-wc/Bliss-Work/` — `rust-services/` (467 `.rs` files, 801 files total, last `.rs` mtime 2026-11-23T09:32:59Z). Manifest of every file with sha256: `AUDIT_SOURCE_MANIFEST.sha256` (this directory) |
| Workspace `Cargo.toml` | sha256 `fbe21d61474435b2042ba854d83cb681a7c4f6702ca7c20c40de352cff1477d8` |
| Workspace `Cargo.lock` | sha256 `aca12a66c8ab71aa4987fed8f5235235ae35515b1acd4f70d77a254dd1e9c7ac`, mtime 2026-11-23 09:33:22Z |
| Tracker / register read | `INVENTORY_16_COMPLETION_MATRIX.md` sha256 `b872e3fd…888b`; `OWNER_DECISIONS_REGISTER.md` sha256 `28fbe254…9353` (both mtime 2026-11-23 09:34:26Z) |
| Legacy reference | git HEAD `63ecf26be2897d947b6158a7b44e474a956c0ac7` (Prod-Sid, 2026-11-12); legacy trees at `<wc>/Bliss-Work/services/*` |
| Frozen snapshot | `/home/blisswork/handoff/blisswork-rust-handoff-20261123T053325Z/` (freeze 2026-11-23T05:33:25Z). **It is stale**: it lacks the whole 2026-11-23 pass (task-svc analytics/export/schedule worker/middleware; telemetry http layer; ws-gateway gateway side) and still contains the telemetry `meeting_sync_state` startup bug |
| Production checkout | `/home/blisswork/projects/Bliss-Work` — its `rust-services/` is an **older partial copy** (253 `.rs` files; auth/billing/email/notification/messaging are stubs or absent). Its `Cargo.lock` equals the frozen one (clean). This host is `Blisswork-prod`; only read-only inspection was performed |
| Legacy `sticky-svc/app/auth.py` | the uncommitted change is identical in the production checkout and working copy; it is an `isinstance` type guard, **not** UUID validation as `Q-STICKY-AUTH` / the sticky-svc migration doc claim (a non-UUID string claim → 500 in legacy, 401 in Rust) |

Limitations: `.env*` and `keys/` were not read (production values of `MEDIA_BACKEND`, `RECORDINGS_ENABLED`, `ROLLUP_TIMEZONE`, `REDIS_URL` scheme, `DATA_KEK_PROVIDER` are unknown); no network (action versions, crate API recall, aiokafka default partitioner are from knowledge, flagged where relied on); the auth-svc auditor did not line-read `admin_reads`, `admin_ops`, invites, members, org, ownership, routing, AEIV signing/webhook (their parity is asserted from headers/route registration only, listed in `01`'s limitations in `SERVICE_BY_SERVICE_FINDINGS.md`); legacy-vs-Rust response-body byte equality was not diffed anywhere. Findings are source-reading results unless marked otherwise.

## 3. Classification summary (16 entries)

| # | Entry | Disposition expected | Audited classification |
|---|---|---|---|
| 1 | auth-svc | Rust | **PARTIALLY_IMPLEMENTED** (captcha route absent; lock; ops wiring) |
| 2 | billing-svc | Rust | **FULLY_IMPLEMENTED_UNVALIDATED** (legacy-equivalent, D-01 isolation layer deliberately not implemented) |
| 3 | doc-converter | Rust | **TESTED_PARITY_PENDING** (labelled PARITY_VALIDATED; evidence stale/unbound; lock breaks build) |
| 4 | email-worker | Rust | **IMPLEMENTATION_BLOCKED** (no SMTP transport; refuses to start) |
| 5 | graph-gw | Retained Node/TS | **RETAINED_NON_RUST** (approval unsigned — ADR-16 PROPOSED) |
| 6 | integrations-svc | Rust | **PARTIALLY_IMPLEMENTED** (KMS provider refused; OpenAPI non-prod routes 404; evidence stale) |
| 7 | messaging-svc | Rust | **PARTIALLY_IMPLEMENTED** (series 501, recordings/S3 refused, 4 routes absent) |
| 8 | notification-svc | Rust | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 9 | region-bridge | Approved migration or retirement | **NOT_IMPLEMENTED** — blocked by owner decision + missing NATS client; **not** RETIREMENT_PENDING (no retirement was decided) |
| 10 | sticky-relay | Rust | **TESTED_PARITY_PENDING** (PARITY_VALIDATED does not hold for current revision) |
| 11 | sticky-svc | Rust | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 12 | task-svc | Rust | **PARTIALLY_IMPLEMENTED** (`recurrence.deadline` 501; no resolver) |
| 13 | telemetry-svc | Rust | **FULLY_IMPLEMENTED_UNVALIDATED** (only `ROLLUP_TIMEZONE=UTC` accepted; "missing sampler/ingest-token" was deliberately removed from legacy 2026-09-07, commit `10d17352`) |
| 14 | ws-gateway | Rust | **PARTIALLY_IMPLEMENTED** (SIGTERM unhandled, no HTTP timeouts/recoverer/OTel, no cluster client, production refusal) |
| 15 | delivery-svc | Rust bin/mode | **FULLY_IMPLEMENTED_UNVALIDATED** (6 open audit findings, TLS env ignored) |
| 16 | outbox-redrive | Rust bin/mode | **FULLY_IMPLEMENTED_UNVALIDATED** (empty-entry protection verified in source) |

Totals: PARITY_VALIDATED 0 · TESTED_PARITY_PENDING 2 · FULLY_IMPLEMENTED_UNVALIDATED 6 · PARTIALLY_IMPLEMENTED 5 · IMPLEMENTATION_BLOCKED 1 · NOT_IMPLEMENTED 1 · RETAINED_NON_RUST 1. COMPILED_UNTESTED 0 (nothing is known to compile).

Note: "FULLY_IMPLEMENTED_UNVALIDATED" means source exists for every legacy surface; it is **not** evidence of compilation, correctness, or parity. Moreover every one of those six also inherits the corrupt-lock blocker, the missing OTel, and (for billing/notification/delivery/redrive) ops wiring still shaped for the legacy images.

## 4. The 18 required questions

1. **Have all 16 inventory entries been accounted for?** Yes — each is dispositioned above with source evidence. Nothing is orphaned: 29 workspace members = 4 tools + 13 crates + 12 services; no `Cargo.toml` directory is unregistered; graph-gw and region-bridge are (correctly) outside the workspace; delivery-svc/outbox-redrive are `[[bin]]`s of `ws-gateway` (`ws-gateway/src/bin/`). The *production checkout's* `rust-services/` is a stale partial copy and should not be treated as the programme state.
2. **Have all intended Rust replacements been implemented?** No. 14 entries have source; none is validated; email-worker cannot send mail; auth-svc, messaging-svc, task-svc, integrations-svc, ws-gateway are partial (see §3).
3. **Are any services still partially implemented?** Yes: auth-svc, integrations-svc, messaging-svc, task-svc, ws-gateway (+ email-worker blocked).
4. **Are any business operations missing?** Yes: CAPTCHA image (`routes/mod.rs` has no route; `captcha.rs:9-10`); SMTP send (`mail.rs:228-232` refusal); recurring meetings, series PATCH incl. title-only, series top-up (messaging `main.rs` installs no resolver); recordings routes ×4 (`GET /recordings/{id}`, `/calls/{id}/recording*`); task `recurrence.deadline` creation and worker deadline resolution for RELATIVE+DAYS/FIXED_TIME (`create.rs:386`, `schedule_worker.rs:313,342`); KMS KEK provider for integrations/task.
5. **Are all legacy APIs and event contracts preserved?** Not demonstrably. Route counts: auth 107/108, messaging 137/141, task 38/38 (one behaviour 501), others route-complete by source reading; contract bodies never diffed. Event contracts preserved on paper (topics/groups/keys), with deltas: outbox byte serialisation differs (compact vs `json.dumps`), no `traceparent` on most Rust producers, null keys become empty keys in two DLQ paths.
6. **Are database schemas and migrations compatible?** Schemas: yes by construction — Rust reuses legacy migration directories unchanged. Runner semantics differ: Rust `bliss_db::migrate` does not prepend `app.bypass_rls` (auth F-auth-05; 3 auth migrations contain DML on RLS tables without setting it themselves) and re-runs a changed applied migration instead of refusing like Go (messaging F-MSG-12, notification F-notif-05). Not verified on a database in this phase; earlier 2026-11-17/18 evidence covers the runner on legacy SQL for task/telemetry only.
7. **Are Kafka partitioning and ordering semantics preserved?** Source level: yes for every producer site. Go-replacing producers use kafka-go `Hash` (legacy Go sets `Balancer: &kafka.Hash{}` explicitly, kafka-go v0.4.48 — sticky-relay `producer.go:106`, messaging `outbox.go:107`, notification `outbox.go:60`, ws-gateway `park.go:136`); Python-replacing producers use Murmur2 = aiokafka `DefaultPartitioner` (no `partitioner=` argument anywhere in legacy). The Murmur2 implementation matches Kafka's published vectors (independently re-implemented by two auditors). Broker level: **no evidence** for Murmur2 against a real aiokafka run, none for the current rdkafka producer with explicit partitions, none for TLS, and the TLS config path is broken (`security.rs:148`). `KafkaPublisher::new` defaults to the Go hash, which would silently mis-partition any future Python-replacing service that forgets `.partitioner(Murmur2)`. Ordering: outbox claim adds an `id` tiebreak; async offset commit means silent commit failures (redelivery only).
8. **Is Redis behaviour compatible?** Keys, TTLs, Lua and channels match for authz (`authz:v:`, `orgsusp:`, `authz:changed`…), sensitive rate limiter (`authrl:`), captcha, presence. Default rate limiters in Rust services use their own keys (D-06 open). `bliss-redis` has **no cluster client**; ws-gateway refuses a multi-URL config (not a regression if production is single-node — compose shows one `redis:7.4-alpine`; the `REDIS_URL` value is in `.env.prod`, unread); messaging silently uses the first URL only; messaging's fleet-wide `rl:*` limiter is not ported (per-pod, 2 replicas ⇒ 2× allowance). `rediss://` TLS against a real server was never run, and delivery-svc/outbox-redrive ignore `REDIS_CA_CERT`/`REDIS_TLS_SKIP_VERIFY`.
9. **Are tenant isolation and authorization preserved?** Preserved-as-legacy for most services (RLS GUC discipline via `bliss-db`; JWT verify order and strings match; refresh-reuse, lockout, TOTP re-read as matching). Billing has **no** RLS (D-01 open); notification/email global records (D-02a/b); messaging runs 70+ paths under blanket system scope and a two-transaction deviation (F-MSG-09); several legacy weaknesses are deliberately preserved (see `SECURITY_AND_TENANT_ISOLATION_AUDIT.md`). Rust adds startup refusals for privileged DB roles that will stop billing staging and may stop other services where roles are superuser. **Not verified against a database.**
10. **Are all external integrations implemented?** No: SMTP (none), S3 and LiveKit egress (none), KMS provider in integrations/task (refused), CAPTCHA renderer (none), NATS for region-bridge (none). Google/Microsoft/Slack/FCM/Razorpay/LiveKit-token paths are written; only integrations-svc was ever exercised, against mock providers.
11. **Are background workers and scheduled jobs complete?** Mostly written; incomplete: messaging series top-up and recording sweeper steps, task-svc deadline-rule occurrences (and the one-hour grace skip silently drops stranded Python-created occurrences — F-task-02), email-worker (cannot start). Ops wiring is Python-shaped for auth/billing/email/notification/messaging/ws-gateway (scripts call `python -m app.jobs.*`, healthchecks call `python`/`wget`; Rust images contain neither).
12. **Are OpenTelemetry and operational requirements complete?** No. Zero OpenTelemetry crates in any `Cargo.toml`/`Cargo.lock`; env-gated syntactic `traceparent` only in sticky/integrations/telemetry; `messaging_db_pool_*` renamed (alerts go blind); ws-gateway SIGTERM unhandled; HTTP timeouts/panic recoverers missing in ws-gateway/notification; blocking Kafka metadata fetch per publish.
13. **Is the Cargo workspace ready to compile?** No — corrupt `Cargo.lock` (see §1.1); additionally email-worker's `smtp-lettre` feature enables a module that imports an undeclared crate under CI's `--all-features`; `ws-gateway/src/frames.rs:138` production `.expect` would fail `clippy -D warnings`; `tools/dev/audit.sh` fails (chrono dependents are not rskafka). Manifest-level checks otherwise clean (members, deps, features, `mod` files, `use bliss_*` declarations).
14. **Has the Rust code actually compiled?** No evidence for the current tree. Last compile evidence: 2026-11-17/18 for shared crates, doc-converter, sticky-relay, tools. The migration docs' "cargo check PASS" rows for sticky-svc and ws-gateway have no artifact in the repo (DOC-ONLY) and predate most of the code.
15. **Have automated tests passed?** Not for current source. 1,056 `#[test]` + 334 async tests + 134 `#[ignore]` (87 need a throwaway PostgreSQL) exist; executed OK only for the shared crates/doc-converter/sticky-relay as of 11-17/18; every service written/changed on 2026-11-23 has "Written-never-run".
16. **Has differential parity been established?** Only historically for doc-converter, sticky-relay (26/26 plain, 9/9 outage; pre-rdkafka) and integrations-svc (16 scenarios/215 steps, 0 unexpected, mock providers, pre-edit source). Never for the other 11 Rust-bound entries.
17. **Are any owner decisions blocking completion?** Yes — D-01, D-02a, D-02b, BW2-03, D-06, D-T1, D-C1, D-I1–D-I10, region-bridge, plus Q-LETTRE, Q-CAPTCHA, Q-OTEL, Q-S3, Q-GRAPHGW and others. All are still open (no signed owner answer exists anywhere). Several decision records are also stale against the source (see `OWNER_DECISION_IMPACT_REPORT.md`). Not every blocker is an owner decision: the corrupt lock, ssl property, SIGTERM, ops wiring are engineering defects.
18. **Can the migration honestly be called successful?** **No.**

## 5. Top findings (full list in the reports)

| ID | Sev | Finding |
|---|---|---|
| F-X-01 | Critical | Corrupt `Cargo.lock` — no `--locked` build possible (`Cargo.lock:292-303,852,1129-1165,1844-1859,2306-2331,3342-3360`) |
| F-auth-01 | Critical | `GET /auth/captcha` unregistered; login/sign-up need it by default (`routes/mod.rs:31-133`, `config.rs:175`) |
| F-email-01 | High | email-worker has no SMTP path and refuses to start (`Cargo.toml:22`, `mail.rs:228-232`) |
| F-X-02 | High | `ssl.minimum.tls.version` not a librdkafka property (`bliss-kafka/src/security.rs:148`); Kafka TLS clients cannot be created |
| F-MSG-01/02 | High | messaging series/recurrence 501 + recordings/S3 refusals + 4 routes absent |
| F-task-01/02 | High | task-svc recurrence deadline 501; stranded series lose occurrences after 1 h |
| F-MSG-03/04 | High | messaging uploads buffered ≈2× `MEDIA_MAX_BYTES` vs 384 MB container; one rejected outbox row stalls the whole topic |
| F-ws-01 | High | ws-gateway handles only SIGINT (`bin/ws-gateway.rs:1580-1585`) — `docker stop` ⇒ SIGKILL |
| F-auth-03 etc. | High | No deploy overlay/ops cutover for auth; healthchecks/scripts for 6 services still call Python/wget |
| F-billing-01 | High | Billing isolation = application predicates only; no RLS (D-01) |
| — | High | Both PARITY_VALIDATED labels stale; graph-gw approval unsigned; D-I6/D-06/Q-STICKY-AUTH records contradict source |

## 6. Where to read next
`INVENTORY_16_AUDIT_MATRIX.md` · `SERVICE_BY_SERVICE_FINDINGS.md` · `LEGACY_TO_RUST_PARITY_REPORT.md` · `CROSS_SERVICE_ARCHITECTURE_AUDIT.md` · `SECURITY_AND_TENANT_ISOLATION_AUDIT.md` · `BUILD_AND_DEPENDENCY_READINESS.md` · `TEST_COVERAGE_AND_EVIDENCE.md` · `OWNER_DECISION_IMPACT_REPORT.md` · `REMAINING_WORK_BEFORE_SUCCESS.md`.
