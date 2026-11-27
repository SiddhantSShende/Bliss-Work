# MASTER MIGRATION AUDIT — BlissWork Go/Python → Rust

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/migration/rust/CROSS_SERVICE_CONTRACT_AUDIT.md` | [Cross-service contract audit (source level)](#merged-record-cross-service-contract-audit-source-level) | `71ca73b40cf27e6e` |


> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/migration/rust/analysis/d01-d02-security-model.md` | [D-01 / D-02 security model: facts for the owner decision](#merged-record-d-01--d-02-security-model-facts-for-the-owner-decision) | `9bc662f03dedafb5` |
> | `docs/migration/rust/analysis/redis-usage.md` | [Redis usage inventory (spec input for the Rust `bliss-redis` crate)](#merged-record-redis-usage-inventory-spec-input-for-the-rust-bliss-redis-crate) | `4a2b8a4ec06b702f` |


> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/migration/rust/analysis/REMAINING_WORK_BEFORE_SUCCESS.md` | [REMAINING_WORK_BEFORE_SUCCESS](#merged-record-remaining_work_before_success) | `3aeb9f67b74bbc4c` |
> | `docs/migration/rust/analysis/INVENTORY_16_AUDIT_MATRIX.md` | [INVENTORY_16_AUDIT_MATRIX](#merged-record-inventory_16_audit_matrix) | `4052474c16c90e8f` |
> | `docs/migration/rust/analysis/OWNER_DECISION_IMPACT_REPORT.md` | [OWNER_DECISION_IMPACT_REPORT](#merged-record-owner_decision_impact_report) | `d9a19d77d240ac9d` |
> | `docs/migration/rust/analysis/CROSS_SERVICE_ARCHITECTURE_AUDIT.md` | [CROSS_SERVICE_ARCHITECTURE_AUDIT](#merged-record-cross_service_architecture_audit) | `899f08974af20acc` |
> | `docs/migration/rust/analysis/SECURITY_AND_TENANT_ISOLATION_AUDIT.md` | [SECURITY_AND_TENANT_ISOLATION_AUDIT](#merged-record-security_and_tenant_isolation_audit) | `d905421e15d04199` |
> | `docs/migration/rust/analysis/BUILD_AND_DEPENDENCY_READINESS.md` | [BUILD_AND_DEPENDENCY_READINESS](#merged-record-build_and_dependency_readiness) | `30fabfc5b78bc98d` |
> | `docs/migration/rust/analysis/TEST_COVERAGE_AND_EVIDENCE.md` | [TEST_COVERAGE_AND_EVIDENCE](#merged-record-test_coverage_and_evidence) | `a0558c1dc5f461e1` |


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
| Tracker / register read | `MIGRATION_STATUS.md` (section "Merged record: Inventory completion matrix (16 entries)") sha256 `b872e3fd…888b`; `OWNER_DECISIONS_REGISTER.md` sha256 `28fbe254…9353` (both mtime 2026-11-23 09:34:26Z) |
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
9. **Are tenant isolation and authorization preserved?** Preserved-as-legacy for most services (RLS GUC discipline via `bliss-db`; JWT verify order and strings match; refresh-reuse, lockout, TOTP re-read as matching). Billing has **no** RLS (D-01 open); notification/email global records (D-02a/b); messaging runs 70+ paths under blanket system scope and a two-transaction deviation (F-MSG-09); several legacy weaknesses are deliberately preserved (see `MASTER_MIGRATION_AUDIT.md` (section below)). Rust adds startup refusals for privileged DB roles that will stop billing staging and may stop other services where roles are superuser. **Not verified against a database.**
10. **Are all external integrations implemented?** No: SMTP (none), S3 and LiveKit egress (none), KMS provider in integrations/task (refused), CAPTCHA renderer (none), NATS for region-bridge (none). Google/Microsoft/Slack/FCM/Razorpay/LiveKit-token paths are written; only integrations-svc was ever exercised, against mock providers.
11. **Are background workers and scheduled jobs complete?** Mostly written; incomplete: messaging series top-up and recording sweeper steps, task-svc deadline-rule occurrences (and the one-hour grace skip silently drops stranded Python-created occurrences — F-task-02), email-worker (cannot start). Ops wiring is Python-shaped for auth/billing/email/notification/messaging/ws-gateway (scripts call `python -m app.jobs.*`, healthchecks call `python`/`wget`; Rust images contain neither).
12. **Are OpenTelemetry and operational requirements complete?** No. Zero OpenTelemetry crates in any `Cargo.toml`/`Cargo.lock`; env-gated syntactic `traceparent` only in sticky/integrations/telemetry; `messaging_db_pool_*` renamed (alerts go blind); ws-gateway SIGTERM unhandled; HTTP timeouts/panic recoverers missing in ws-gateway/notification; blocking Kafka metadata fetch per publish.
13. **Is the Cargo workspace ready to compile?** No — corrupt `Cargo.lock` (see §1.1); additionally email-worker's `smtp-lettre` feature enables a module that imports an undeclared crate under CI's `--all-features`; `ws-gateway/src/frames.rs:138` production `.expect` would fail `clippy -D warnings`; `tools/dev/audit.sh` fails (chrono dependents are not rskafka). Manifest-level checks otherwise clean (members, deps, features, `mod` files, `use bliss_*` declarations).
14. **Has the Rust code actually compiled?** No evidence for the current tree. Last compile evidence: 2026-11-17/18 for shared crates, doc-converter, sticky-relay, tools. The migration docs' "cargo check PASS" rows for sticky-svc and ws-gateway have no artifact in the repo (DOC-ONLY) and predate most of the code.
15. **Have automated tests passed?** Not for current source. 1,056 `#[test]` + 334 async tests + 134 `#[ignore]` (87 need a throwaway PostgreSQL) exist; executed OK only for the shared crates/doc-converter/sticky-relay as of 11-17/18; every service written/changed on 2026-11-23 has "Written-never-run".
16. **Has differential parity been established?** Only historically for doc-converter, sticky-relay (26/26 plain, 9/9 outage; pre-rdkafka) and integrations-svc (16 scenarios/215 steps, 0 unexpected, mock providers, pre-edit source). Never for the other 11 Rust-bound entries.
17. **Are any owner decisions blocking completion?** Yes — D-01, D-02a, D-02b, BW2-03, D-06, D-T1, D-C1, D-I1–D-I10, region-bridge, plus Q-LETTRE, Q-CAPTCHA, Q-OTEL, Q-S3, Q-GRAPHGW and others. All are still open (no signed owner answer exists anywhere). Several decision records are also stale against the source (see `MASTER_MIGRATION_AUDIT.md` (section below)). Not every blocker is an owner decision: the corrupt lock, ssl property, SIGTERM, ops wiring are engineering defects.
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
`MASTER_MIGRATION_AUDIT.md` (section below) · `SERVICE_BY_SERVICE_FINDINGS.md` · `SERVICE_BY_SERVICE_FINDINGS.md` (section "Merged record: LEGACY_TO_RUST_PARITY_REPORT") · `MASTER_MIGRATION_AUDIT.md` (section below) · `MASTER_MIGRATION_AUDIT.md` (section below) · `MASTER_MIGRATION_AUDIT.md` (section below) · `MASTER_MIGRATION_AUDIT.md` (section below) · `MASTER_MIGRATION_AUDIT.md` (section below) · `MASTER_MIGRATION_AUDIT.md` (section below).


---

## Merged record: REMAINING_WORK_BEFORE_SUCCESS

> **Former file:** `docs/migration/rust/analysis/REMAINING_WORK_BEFORE_SUCCESS.md` (last modified 2026-11-25, SHA-256 `3aeb9f67b74bbc4c…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Prioritized list of everything required before the migration can be called successful. Derived from the audit (2026-11-24); nothing here was done. Item types: **[ENG]** engineering defect, **[OWNER]** needs an owner decision (not made here), **[VAL]** needs isolated validation on an approved dev host (never on `Blisswork-prod`), **[OPS]** deployment/runbook work. References: finding IDs in `SERVICE_BY_SERVICE_FINDINGS.md` / `CROSS_SERVICE_ARCHITECTURE_AUDIT.md`.

Preconditions that apply to everything: first real build/test runs only on an approved dev host; no commits/pushes/deploys without explicit authorization (standing project rule); every status stays `SOURCE_*` until revision-bound evidence exists.

### P0 — Nothing else can start until these are done

1. **[VAL/ENG] Regenerate `rust-services/Cargo.lock` on a dev host** (F-X-01). Diff against the frozen lock (`fde785e2…`) and review the 25 undocumented version bumps (`base64 0.22→0.23`, `getrandom 0.3→0.4`, `nix 0.30→0.32`, `syn 2→3`, `rand 0.8/0.9→0.10`, `thiserror 1→2` …) — either accept them and fix the manifests/APIs they break, or restore the ≤old majors. Add a CI step that fails on duplicate or dangling lock entries (the existing "0 problems" static check compared names only).
2. **[ENG] Make the workspace compile**: iterate `cargo check --workspace --all-targets --locked` to green. Expect work in the pieces written from memory of the API: `redis 1.8` (`AsyncConnectionConfig`, TLS options in `bliss-redis`), `ring` RSA (`notification push.rs`), `lettre` (after item 6), serde `rc` for `Arc<RawValue>` (ws-gateway), axum 0.8 routing/`MatchedPath`, rdkafka 0.38 admin/metadata. Remove the `.expect` at `ws-gateway/src/frames.rs:138`; resolve the `size.rs` orphan.
3. **[ENG] Fix the Kafka TLS property**: remove/replace `ssl.minimum.tls.version` in `bliss-kafka/src/security.rs:148` (not a librdkafka 2.12.1 property); add a unit test that builds a client config for each security protocol; then run the broker suite with TLS and SASL.
4. **[VAL] Re-run the whole shared-crate evidence set against the new tree** (crypto interop, db/RLS, kafka broker, redis live, authz live, auth live) and **record source hashes** in every evidence artifact so evidence binds to a revision.

### P1 — Missing or refused functionality (the conversion is incomplete without these)

5. **auth-svc [ENG/OWNER]** — implement `GET /auth/captcha` (route + renderer): needs Q-CAPTCHA (raster/font crate approval) or an owner-approved alternative; until then login/sign-up fail by default (F-auth-01). Also decide slug transliteration (`deunicode`). Remove the dead `GET /auth/captcha` rate-limit rule only if the route is intentionally dropped.
6. **email-worker [OWNER/ENG]** — approve and add `lettre` (Q-LETTRE), change `smtp-lettre = ["dep:lettre"]`, regenerate lock, compile and test the SMTP transport; generate Jinja goldens for every template (F-email-01..05). Decide Q-LEGACY-FLAWS (DLQ email leak, non-UUID wedge, swallowed DLQ failure).
7. **messaging-svc [OWNER/ENG]** — D-T1 resolver then recurring meetings, series PATCH, top-up (F-MSG-01); recordings routes ×4 + Egress + `RECORDINGS_ENABLED` (Q-S3); S3 media backend (F-MSG-02); bounded streaming for uploads/downloads (F-MSG-03); per-row Kafka rejection handling in the outbox poller (F-MSG-04); fleet-wide `rl:*` limiter (F-MSG-05); `messaging_consumer_lag`, restore `messaging_db_pool_*` metric names (F-MSG-08/10); first DB/Redis/Kafka test suite (legacy has 102 DB test files).
8. **task-svc [OWNER/ENG]** — D-T1 `TimeZoneResolver` implementation wired in `main.rs`; stop the one-hour grace skip from silently dropping stranded occurrences (F-task-02); `POST /tasks` with `recurrence.deadline`; org purge of `outbox` plaintext (F-task-08, decision).
9. **integrations-svc [OWNER/ENG]** — decide D-I1–D-I10 and wire the chosen behaviour; replace the hard KMS refusal with the existing `VaultTransitKekProvider` (or decide not to) — also task-svc (F-IS-01); non-prod `/docs`,`/redoc`,`/openapi.json` if required (Q-OPENAPI).
10. **ws-gateway [ENG]** — SIGTERM handling (F-ws-01); HTTP server timeouts and panic recoverer (F-ws-02/03); add `healthcheck` subcommand, HEALTHCHECK/EXPOSE and a compose overlay (F-D1); Redis TLS env parity for delivery-svc/outbox-redrive (F-del-02); Redis Cluster client or an explicit owner statement that prod stays single-node; the six open delivery findings; 1013 close on failed hydrate (F-ws-07); remove the production refusal only after validation.
11. **region-bridge [OWNER]** — decide migrate vs retire after read-only verification of whether it runs anywhere (containers, `BRIDGE_PEER_REGIONS`, consumer-group offsets, `routing.events.v1` traffic, port 7222). Migration also needs a NATS JetStream crate and a two-region acceptance environment; retirement needs an approved change removing profile/overlay/credentials/ACLs/monitoring.
12. **billing-svc [OWNER/ENG]** — D-01 answer; if B: policy migration, `org_id` on `credit_purchase_attempts`/outbox, system-scope paths, role provisioning, rate limiting; resolve Q-BILLING-ROLE (superuser refusal blocks the staging stack).
13. **graph-gw [OWNER]** — obtain the signed approval (ADR-16 is PROPOSED); until then label it RETAINED_NON_RUST (unapproved).

### P2 — Cutover-blocking operational wiring

14. **[OPS/ENG] Ops cutover plan for six services** — scripts (`purge-orgs.sh`, `billing-sync.sh`, `redact-expired-secrets.sh`, `refresh-token-prune.sh`, `prune-event-tables.sh`, `run-billing-reconciliation.sh`), `prometheus/rules/authorization.yml:98` runbook text, and compose healthchecks (`python …`, `wget …`) for auth, billing, email-worker, notification, messaging, ws-gateway assume the legacy images. Provide `deploy/docker-compose.rust.yml` overlays (auth-svc has none) and update runbooks. The GDPR purge job must be proven to run after any image swap.
15. **[ENG] Migration runner parity** — prepend `app.bypass_rls` (auth 0018/0029/0031 depend on it) and refuse a changed applied migration like Go (F-auth-05, F-MSG-12, F-notif-05).
16. **[ENG] Kafka producer hardening** — cache metadata instead of a blocking `fetch_metadata` per publish (F-X-09); decide sync vs async offset commit and surface commit failures (F-X-12); preserve null keys where legacy had them (F-X-15); make `KafkaPublisher::new` require an explicit partitioner (F-X-19); unify the five outbox loops/constants (900,000 vs 1<<20; dead `Outbox` API that dead-letters at 8 attempts instead of 600) (F-X-08); preserve outbox payload bytes or confirm no byte-level consumer (F-X-16).
17. **[ENG] OpenTelemetry** — approve the crate set (Q-OTEL) and implement spans + `traceparent` propagation on HTTP and Kafka for every service (0 OTel crates exist today); only then can "OpenTelemetry coverage" be claimed.
18. **[ENG] Supply-chain gate** — update `deny.toml`, `.cargo/audit.toml`, `tools/dev/audit.sh` for the rdkafka build graph; settle D-C1 (chrono) and D-08/D-09; re-run `cargo deny`/`cargo audit`.

### P3 — Validation required before any status can move

19. **[VAL] Per-service test execution** on a dev host: unit; PostgreSQL/RLS (87 ignored tests via `tests/run-postgres-tests.sh`); Redis; Kafka broker (including **Murmur2 against a real aiokafka producer on a multi-partition topic**, rdkafka explicit-partition/idempotent producer ACL `IDEMPOTENT_WRITE`, partition-count change); HTTP assembled-stack tests; WebSocket tests; security tests (JWT forgery, CSRF, replay, lockout); failure-recovery and concurrency tests (outbox single drainer, refresh-reuse matrix, broker outage, Redis outage).
20. **[VAL] Differential parity** against the real legacy images for: auth, billing, email-worker, notification, messaging (incl. crypto corpus for BW2-03), task, telemetry, sticky-svc, ws-gateway/delivery/redrive; re-run for integrations-svc (post-edit, then against real or sandbox providers), doc-converter and sticky-relay on the current revision (`PARITY_VALIDATED` labels must be re-earned with hashes recorded). Include the legacy-vs-Rust DST/zoneinfo suite for D-T1.
21. **[VAL] Docker builds and container smoke** for all 12 images; extend CI to build each image and run the existing 22 suite scripts (only 6 are wired); then run CI on GitHub at least once.
22. **[OWNER/VAL] BW2-03** — correlate captured 401s, run the Go↔Rust↔Python crypto corpus incl. `hashtext` vs `hashtextextended` in a mixed fleet; sign off messaging cutover.

### P4 — Documentation and records hygiene

23. Correct stale records: D-06 (task limiter exists), D-I6 (Vault provider exists), Q-STICKY-AUTH (type guard, not UUID validation; identical in both trees), Q-TELEM (removed 2026-09-07), decision records saying NOT_STARTED, "no Rust on host" statements, `UNVALIDATED_SOURCE_CHANGES.md:5` lock claim, `ws-gateway-migration.md` PASS rows without artifacts, stale headers (`auth-svc routes/internal.rs:15`, `jobs.rs:13`, `route_consumer.rs`), "20 fixed" count (19) and finding #26 status in `delivery-svc-audit.md`.
24. Reconcile the production checkout's stale partial `rust-services/` copy with the working copy before any merge; decide where the authoritative tree lives; refresh the backup.
25. Record where Rust toolchain files on the production host came from and clean `rust-services/target` per the 2026-11-20 incident follow-up (the docs say none is installed; the host has it).

### Exit criteria for "successful"

All of: P0 done; every Rust-bound entry has no 501/refused/missing surface (or an owner-approved documented exclusion); every owner decision answered in writing and implemented; revision-bound compile, test and differential evidence for the exact commit being cut over; broker-level partition evidence; OTel present; ops wiring/overlays/runbooks proven in a staging rehearsal; CI green on GitHub; separate explicit authorization for production deployment.


---

## Merged record: INVENTORY_16_AUDIT_MATRIX

> **Former file:** `docs/migration/rust/analysis/INVENTORY_16_AUDIT_MATRIX.md` (last modified 2026-11-25, SHA-256 `4052474c16c90e8f…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Independent audit matrix, 2026-11-24. Legend: **M** = matches legacy on reading source · **P** = partial · **G** = gap · **NV** = not verified (needs isolated validation) · **n/a** = legacy has none. "Build evidence" is always *none for the current tree* unless stated; the workspace lock is corrupt (F-X-01) so every row inherits "cannot build `--locked`". Detail and `path:line` evidence: `SERVICE_BY_SERVICE_FINDINGS.md`.

`W` = `/home/blisswork/work/rust-migration-wc/Bliss-Work`. LOC = Rust `.rs` lines.

### A. Overview

| # | Entry | Legacy | Rust (LOC) | Workspace member | Final classification |
|---|---|---|---|---|---|
| 1 | auth-svc | Python `services/auth-svc` (21.4k app lines, 108 routes, 33 migrations, 7 CLIs) | `rust-services/auth-svc` (17.0k) | yes | **PARTIALLY_IMPLEMENTED** |
| 2 | billing-svc | Python (10.7k incl. tests; 24 routes, 10 migrations) | `billing-svc` (8.6k) | yes | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 3 | doc-converter | Python stdlib `http.server` | `doc-converter` (3.2k) | yes | **TESTED_PARITY_PENDING** |
| 4 | email-worker | Python Kafka consumer, no HTTP | `email-worker` (6.5k) | yes | **IMPLEMENTATION_BLOCKED** |
| 5 | graph-gw | Node/TS (1.9k; 2 read-only queries) | none by design | no (correct) | **RETAINED_NON_RUST** |
| 6 | integrations-svc | Python (9 business routes + outbox/refresh/org-consumer) | `integrations-svc` (11.0k) | yes | **PARTIALLY_IMPLEMENTED** |
| 7 | messaging-svc | Go (77k incl. 102 DB test files; 141 route entries) | `messaging-svc` (26.2k, 5 bins) | yes | **PARTIALLY_IMPLEMENTED** |
| 8 | notification-svc | Go (11 routes) | `notification-svc` (5.0k) | yes | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 9 | region-bridge | Go (2.8k, NATS JetStream ↔ Kafka) | none | no | **NOT_IMPLEMENTED** (blocked by owner decision; not retirement-pending) |
| 10 | sticky-relay | Go (0.9k) | `sticky-relay` (2.3k) | yes | **TESTED_PARITY_PENDING** |
| 11 | sticky-svc | Python (4.4k) | `sticky-svc` (4.0k) | yes | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 12 | task-svc | Python (20.5k; 38 routes) | `task-svc` (16.5k) | yes | **PARTIALLY_IMPLEMENTED** |
| 13 | telemetry-svc | Python (14.3k; 10 API + 3 ops routes) | `telemetry-svc` (13.3k) | yes | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 14 | ws-gateway | Go (23.3k) | `ws-gateway` (13.5k incl. 3 bins) | yes | **PARTIALLY_IMPLEMENTED** |
| 15 | delivery-svc | Go `cmd/delivery-svc` | `ws-gateway/src/bin/delivery-svc.rs` + `route_consumer.rs`, `park.rs`, `router.rs`, `fanout.rs` | via ws-gateway | **FULLY_IMPLEMENTED_UNVALIDATED** |
| 16 | outbox-redrive | Go `cmd/outbox-redrive` | `ws-gateway/src/bin/outbox-redrive.rs` + `park.rs`, `redrive.rs` | via ws-gateway | **FULLY_IMPLEMENTED_UNVALIDATED** |

Shared: 13 crates (16.2k) + 4 tools (3.6k); 29 members confirmed (`rust-services/Cargo.toml`).

### B. Parity dimensions (source-reading verdicts)

| # | Functional | Security | Database | Kafka | Redis | Workers/jobs | External integrations |
|---|---|---|---|---|---|---|---|
| 1 auth | P — 107/108 routes; **captcha route absent** | P→M — verify order/strings, reuse detection, lockout, TOTP, argon2 params read as matching; unbounded Argon2 concurrency; legacy weaknesses kept | P — RLS GUC kept; startup FORCE-RLS check new; migration runner omits `bypass_rls` prepend (3 migrations affected) | P/NV — murmur2 (matches aiokafka default); blocking metadata fetch per publish; no traceparent | M — keys/TTL/Lua/channels identical; default limiter not bucket-compatible (D-06) | M (source) — 5 loops + 7 CLIs + 2 extra; **ops scripts/healthcheck still Python; no deploy overlay** | P — AEIV/doc-converter/Prom ported, none executed |
| 2 billing | M (source) — 24/24; one 405-vs-fallthrough nuance | P — webhook HMAC sound; **no RLS (D-01)**; no limiter; internal token service-wide | P — SQL unchanged; txn advisory locks (idle-in-txn over Razorpay call) | M/NV — murmur2, lock key same | M — authz guard only | M — outbox, `run-renewals`, `run-reconciliation` | P — Razorpay/FX written; mock tests none |
| 3 doc-converter | M — evidence-backed historically | M — sandbox/limits tested historically | n/a | n/a | n/a | n/a | n/a |
| 4 email-worker | P — all consumers written | P — legacy flaws kept (DLQ leaks email; wedge on non-UUID id) | P — statements unchanged; no RLS (D-02a) | P — 3-state claim/DLQ; async commits | M — presence ZRANGEBYSCORE | M | **G — no SMTP; refuses to start** |
| 5 graph-gw | n/a (retained) | n/a | n/a | n/a | n/a | n/a | upstream `/auth/users`, `/inbox/peers` present in Rust with matching keys (source only) |
| 6 integrations | P — 9 routes M; non-prod `/docs` 404 | P — token encryption via `bliss-crypto`; extra hardening in MS chat id | P — tenant scope; callback state in system scope | P — murmur2; consumer reconnect/offset-reset constants (D-I9) | P — D-06 | M (source) — same constants | **P — KMS refused (D-I6, but `VaultTransitKekProvider` exists in `bliss-crypto`)**; providers mock-tested only |
| 7 messaging | **P — 137/141 routes; series 501; 4 recording routes absent** | P — JWT lib different; fleet limiter absent; blanket system scope; 2-txn deviation | P — schema reused; runner semantics differ; `hashtext` vs `hashtextextended` | P — FNV correct; **no per-row rejection handling (one row stalls topic)**; no lag gauge | P — `rl:*` not ported; first URL only | P — sweepers faithful; top-up skipped | **G — LiveKit Egress, S3 absent**; LiveKit token/webhook M |
| 8 notification | M (source) — 11/11 | P — D-02b cross-org + token reassignment preserved; auth stricter | P — no RLS (D-02b) | P — in-process seek-back vs legacy restart; FNV correct | M | M | M (source) — FCM v1; `ring` RSA API from memory |
| 9 region-bridge | G | G | G | G | G | G | G (no NATS crate in lock) |
| 10 sticky-relay | M (historical evidence) | M | n/a | M — FNV vs Go oracle 33,852 placements (pre-rdkafka) | n/a | M | n/a |
| 11 sticky-svc | M (source) | P — D-06 | P | M/NV — murmur2; W3C `traceparent` fix verified in `trace.rs` | M | M | n/a |
| 12 task | **P — 38/38 routes; `recurrence.deadline` 501** | P — org purge leaves `outbox` plaintext rows (legacy flaw); limiter added vs decision doc | P | M/NV — murmur2; CachedAuth single verify verified | P — D-06 | **P — deadline occurrences with DAYS/FIXED_TIME silently dropped after 1 h** | P — KMS refused |
| 13 telemetry | M (source) — 10+3 | P — org purge omits 3 tables (legacy gap kept) | M — startup check fixed in WC (frozen snapshot still has bug) | n/a (consumer only) | P — D-06 | M | n/a |
| 14 ws-gateway | P — gateway side written; gaps below | P — `/presence/query` cross-org oracle & token-in-query (legacy kept); peer push signed | n/a | M — FNV | P — **no cluster client**; refuses multi-URL | M (source) | n/a |
| 15 delivery | M (source) — 19 "fixed" claims all hold; 6 open + 1 accepted + 1 inherited | M | n/a | M — FNV; blocking parker | P — **ignores `REDIS_CA_CERT`/`REDIS_TLS_SKIP_VERIFY`**, `REDIS_CLUSTER_URLS` residue in gateway bin | M | n/a |
| 16 redrive | M — empty-entry protection verified (`park::decode` rejects bad base64 before any write) | M | n/a | n/a (consumer) | P — TLS env ignored | M | n/a |

### C. Build, tests, gaps, decisions

| # | Build evidence (current tree) | Test evidence | Key known gaps | Owner decisions |
|---|---|---|---|---|
| 1 | none; static: lock corrupt; 2 unused deps; stale headers | 98 unit tests never run; no integration/DB/redis/kafka/http/differential; no `tests/` | captcha; ops wiring; Argon2 bound; migration runner `bypass_rls`; `Content-Length`-less 1–2 MiB body | D-06, D-04, D-07, BW2-03, JWT aud, D-10, Q-CAPTCHA, Q-DBPOOL |
| 2 | none; healthcheck/`REQUESTS` stale | 50 unit + 5 `#[ignore]` PG; legacy ~175 tests unmirrored | D-01 RLS; superuser refusal blocks staging; Python-shaped ops | **D-01**, Q-BILLING-ROLE |
| 3 | last built 2026-11-17 (image); current lock can't build | 45 unit + 10 integration + sandbox + parity executed 2026-11-17; **no hashes bound** | none behavioural; zip acceptance corpus | — |
| 4 | **cannot compile under `--all-features`** (`lettre` undeclared) | 77 unit (fakes), 4 PG ignored | SMTP; template goldens; legacy flaws | **D-02a**, Q-LETTRE, Q-LEGACY-FLAWS |
| 5 | n/a | n/a | unsigned approval | Q-GRAPHGW |
| 6 | none for edits; 8 files changed after last evidence | differential 16 scenarios/215 steps, 0 unexpected, mock providers, pre-edit | KMS; `/docs`; OTel; real providers | D-I1..D-I10, D-06, D-C1, D-03 |
| 7 | none; Dockerfile "never built"; image lacks `wget` | 165 unit; **0 DB tests** (legacy 102) | series/recordings/S3; limiter; outbox rejection handling; memory buffering | BW2-03, D-T1, D-C1, Q-S3, Q-RLS-WIDEN, Q-BACKFILL |
| 8 | none; `ring` API from memory | 41 unit + 7 PG ignored | OTel, recoverer, ReadHeaderTimeout; Go UUIDv5 vector | **D-02b**, D-06 |
| 9 | n/a | n/a | whole entry | **region-bridge** |
| 10 | built 2026-11-18 (pre-rdkafka); current `bliss-kafka` uncompiled | plain 26/26, outage 9/9 (11-18) | rerun on rdkafka; IDEMPOTENT_WRITE ACL | Q-PART |
| 11 | none; 7/8 src files changed after freeze | 27 unit; no evidence dir (doc gate tables DOC-ONLY) | OTel; `/docs/oauth2-redirect`; auth.py question mis-stated | D-06, Q-STICKY-AUTH |
| 12 | none | 133 tests, 35 ignored; none run | deadlines; resolver; export/analytics unverified; purge leaves outbox | **D-T1**, D-06, D-C1 |
| 13 | none; `audit.sh` red | 126 tests, 22 ignored; none run | non-UTC rollup refused; org purge omission | D-06, D-C1/D-T1, Q-TELEM (resolved: removed from legacy) |
| 14 | none; image has no HEALTHCHECK/EXPOSE/overlay; refuses `TB_ENV=production` | 213 tests; none run | SIGTERM; timeouts; recoverer; OTel; cluster; 1013 close | — (cutover gate) |
| 15 | none | in 213 above | 6 open audit findings; TLS env | — |
| 16 | none | in 213 above | `-apply=true` form; SIGTERM; TLS env | — |

Classification rule applied: any missing route/worker/integration, 501/refusal, placeholder, or known legacy gap prevents `FULLY_IMPLEMENTED_UNVALIDATED`; `PARITY_VALIDATED` requires revision-bound evidence (none exists, so 0 entries qualify); `COMPILED_UNTESTED` requires a compile log of the current tree (none exists).


---

## Merged record: OWNER_DECISION_IMPACT_REPORT

> **Former file:** `docs/migration/rust/analysis/OWNER_DECISION_IMPACT_REPORT.md` (last modified 2026-11-25, SHA-256 `d9a19d77d240ac9d…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

For each decision: affected functionality, implementation currently present, behaviour still missing, impact of each option, existing recommendation, and what cannot be concluded without approval. **No decision was made or assumed in this audit.**

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---
## Lead summary

* **Every decision is open.** No signed "Owner answer" exists in `OWNER_DECISIONS_REGISTER.md`, `owner-decisions.md`, `decisions/*`, or elsewhere.
* The rule used by the implementers (reproduce legacy behind a named boundary; add nothing the legacy lacks) is respected in source for D-01, D-02a/b, D-T1, D-I1–D-I10 (compile-time constants all `false`), D-C1.
* **Decision records that are now stale or wrong against the source** (the owner would decide on false premises): D-06 says no limiter was added in task-svc, but `task-svc/src/middleware.rs:19-33` ships one; D-I6 says only `DevKekProvider` exists in `bliss-crypto`, but `VaultTransitKekProvider` exists (`bliss-crypto/src/vault.rs:32-215`, wired in auth-svc and messaging-svc); billing/email/notification/messaging decision records still say NOT_STARTED; `Q-STICKY-AUTH` mis-describes the uncommitted `auth.py` change (type guard, not UUID validation; identical in both trees); `Q-TELEM` is answerable from git history (desktop sampler/ingest-token removed 2026-09-07, commit `10d17352`); the D-T1 packet's premise that recurrence maths is zone-independent in legacy **is true** (confirmed), so only DAYS/FIXED_TIME deadline resolution needs the resolver — but the messaging-svc series logic *is* zone-dependent.
* **New decisions the audit surfaced that are not in the register:** ops cutover plan for Python-shaped scripts/healthchecks; whether to disable CAPTCHA vs build/approve a renderer; one-hour grace skip semantics in task-svc schedule worker; superuser-role refusal vs billing staging; whether `bliss-db` migration runner must prepend `bypass_rls`; graph-gw formal approval; Kafka TLS property fix is an engineering defect, not a decision.

---


## PART B — OWNER DECISIONS AUDIT

### B.0 Are any decisions closed?
**No.** Read in full: `OWNER_DECISIONS_REGISTER.md` (83 lines), `owner-decisions.md` (67), `decisions/{D-01,D-02,BW2-03,D-06,D-T1,D-C1,D-I-integrations,region-bridge-disposition}.md`, `analysis/d01-d02-security-model.md` (structure + sections 0-1 read, remaining sections consulted for evidence), `graph-gw-retained-disposition.md`. Every "Owner answer" cell is empty or `_open_`: register `OWNER_DECISIONS_REGISTER.md:14-27` (D-01 … JWT aud), `:70-82` (Q-*); decision forms `D-01…md:158-168`, `D-02…md:143-152`, `BW2-03…md:118-126` have blank answer columns. The only non-empty answer cells are "confirm default"/"confirm"/"re-run gate"/"open (config question)" for D-05/D-07/D-08-09/D-03-04/aud — instructions, not answers. `grep -ri "Owner answer|owner answered|owner approved|owner confirmed|approved by"` across `docs/migration`, `docs/architecture/rust-target` and both STATUS files returned only column headers and "needs explicit owner answer" text. No signed line, no email/ticket reference, no handoff-snapshot record (handoff `08-OUTSTANDING-SOURCE-AND-OWNERSHIP-RISKS.md:21-22` lists D-01/D-02 as outstanding). Git: no commit touches an owner-answer. **All decisions below are genuinely open** (graph-gw "approval" = open per Q-GRAPHGW).

Staleness warning (applies to several rows): decision packets still say "billing-svc / email-worker / notification-svc / messaging-svc are NOT_STARTED" (e.g. `D-01…md` last section, `D-02…md`, `BW2-03…md`, `MASTER_TRACKER.md:107`, `MIGRATION_STATUS.md:45`); source now contains substantial unvalidated Rust for all of them (billing-svc 8,322 loc under `rust-services/billing-svc/src`). Status text in those packets is out of date; the code boundaries they describe do exist.

Convention: "Rust today" = verified in source; "never compiled/run" applies to all of it unless stated (evidence dirs are `phase0` (2026-11-17/18), doc-converter, sticky-relay, integrations-svc/differential).

---
### D-01 — billing tenant isolation (entry 2)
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

### D-02a — email-worker `email_consumed` / `mail_transport` (entry 4)
1. **Affected:** RLS/org column/grants/retention for the two worker tables; org-deletion and retention policy. `mail_transport.covered_envelopes` holds recipient email addresses.
2. **Rust today:** `email-worker/src/pg_store.rs:1-17` — legacy statements ported 1:1; "NO RLS policy, NO org column, NO schema change, NO tenant scope"; every statement in `begin_system(CrossOrgWorker)` (`pg_store.rs:33-36`, calls at 84,105,150,196,263,289). `ports.rs:42` documents the same. Ids bound as text + `::uuid` cast to reproduce legacy non-UUID failure. **SMTP transport is a hard startup refusal in the default build**: `mail.rs:228-231` "this build has no SMTP transport ... refusing to start"; `Cargo.toml:17-22` feature `smtp-lettre = []` (empty, `lettre` not added); `lettre` absent from `Cargo.lock`.
3. **Missing:** org attribution / RLS / retention / org-delete behaviour; separately (Q-LETTRE) actual mail sending.
4. **Impact:** (worker-only global state, recommended) none to code, add grants + retention; (redesign with trusted org on new rows) schema change + bounded policy for historical rows (cannot backfill); (application-only unhardened) least effort, only barrier is query correctness. Changing scope would change claim-before-org-check semantics (`D-02…md`; `worker.rs:23`).
5. **Recommendation:** classify as worker-only operational state, global dedup, narrow grants, defined short retention for `mail_transport`, no org backfill (`decisions/D-02…md` form rows 1-3).
6. **Cannot conclude:** that email data is tenant-isolated at DB level; retention duration; historical-row treatment. Note the packet's "NOT_STARTED" is stale.

### D-02b — notification-svc (entry 8)
1. **Affected:** RLS on `notifications`/`device_tokens`/`outbox`/`consumed_events`; cross-org recipient visibility; `device_tokens` global reassignment; org purge/retention.
2. **Rust today:** `notification-svc/src/access.rs:1-30,39-47` — `Access::User{org,user}` -> `Db::begin(Tenant.with_caller(user))` (sets `app.org_id`,`app.user_id`; unread); `Access::System` -> `begin_system(CrossOrgWorker)` for consumer/purge/outbox/readiness/retention/push token lookup (`prune.rs:71,81`, `push.rs:200,207`, `repo.rs:132`). User reads/marks keyed by `recipient_id` only (`repo.rs:70,181,196,205,214,231-243`), preserving cross-org read. `device_tokens` upsert rewrites `org_id,user_id,device_id` on token conflict (`repo.rs:352-358`) = legacy reassignment preserved. `require_forced_rls` not called (`access.rs:19`); role-bypass check present (`main.rs:85`). Guard options default (`ProbeAfterWindow`, label `go-http`, `main.rs:143-145`) — consistent with Go.
3. **Missing:** any policy migration; decision on device-token reassignment authorisation; org-delete/retention scope; org-keyed alternative.
4. **Impact:** preserve (recommended) = no behaviour change; org-keyed notifications would hide notifications after org switch (a legacy DB test asserts the opposite: `services/notification-svc/internal/httpapi/read_notification_db_test.go`) and need a data migration; forbidding token reassignment changes device re-registration semantics (a device moved between accounts would be rejected or require a narrow system op).
5. **Recommendation:** preserve recipient-owned cross-org access; if RLS, key to verified user not org; token reassignment = owner decides, and if kept, a narrowly authorised operation; purge/outbox/FCM cleanup as system ops.
6. **Cannot conclude:** whether cross-user token takeover is acceptable (a security-relevant property: any authenticated user presenting a known token string moves that device's pushes to themselves, preserved from legacy); DB-level isolation claims.

### BW2-03 — messaging authentication / crypto (entry 7)
1. **Affected:** promotion of the messaging JWT shim to production auth; refresh/reuse semantics; Go-vs-Rust crypto interop sign-off; 401 root cause.
2. **Rust today:** `messaging-svc/src/auth.rs:1-25` — "faithful shim over `bliss-auth`" for Go `jwtauth` contract: case-sensitive `Bearer ` prefix, all verification failures collapse to `401 {"error":"invalid token"}`, guard statuses `401/403/503`, `authdiag` log lines (no token). Explicitly marked BLOCKED (item 4) with unproven items: kid-less tokens, algorithm set, `exp:0`, 30 s skew vs Go `jwx`. Crypto: `messaging-svc/src/crypto_boundary.rs:31-65` uses `bliss-crypto` incl. `VaultTransitKekProvider`; `bliss-crypto` = AES-256-GCM envelope, org-id AAD. Evidence: `evidence/phase0/crypto-interop.txt` (2026-11-17): Rust <-> **Python** `Cryptor` only (198 ciphertexts/3 KEKs, 1746 Rust items, 0 mismatches). **No Go<->Rust evidence**: Go interop test `services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go` exists but no execution log; no Rust test consumes Go vectors (grep of `messaging-svc`,`bliss-crypto` for `crypto_interop_vectors`/`testdata` = none). The Vault provider (`crates/bliss-crypto/src/vault.rs`) is not covered by that evidence (dev KEK only, as far as the log shows).
3. **Missing:** 401 classification (needs production log correlation — not code); three-way Go/Rust/Python corpus; Vault Transit tests; messaging cutover sign-off; equivalence proof Go `jwx` vs PyJWT-semantics verifier.
4. **Impact:** treat 401 as JWT/client-path (recommended) = no crypto change; changing refresh rotation/grace before reproduction weakens reuse detection; changing envelope risks unreadable history; accept residual risk of porting auth before 401 classified vs hold auth port.
5. **Recommendation:** accept investigation framing, forbid refresh changes until reproduced, confirm envelope/AAD/key-version contract, hold auth part, proceed with crypto/storage, approve request-id-correlated capture (no tokens).
6. **Cannot conclude:** that messaging 401s are not crypto; that Go-written ciphertext decrypts in Rust and vice versa; that the Rust verifier accepts/rejects the same token set as Go.

### D-06 — rate-limit bucket compatibility (entries 1, 6, 8, 11, 12, 13)
1. **Affected:** exact bucket sharing with running Python (slowapi) replicas during mixed rollout; per-route budgets; `X-RateLimit-*` headers; fail-closed export.
2. **Rust today (source differs from the packet):** `D-06-task-svc-rate-limits.md` and `task-svc/src/availability.rs:13` say "task-svc has no limiter". **Contradicted:** `task-svc/src/middleware.rs:19-33` documents and `app.rs:25,93` wires `RateLimiter` (fixed-window Redis `INCR` `<key>:<minute>`), default 600/min, `GET /tasks/export` 15/min (`export.rs:15-16`), hide/unhide 60/min, key `user:<id>` else hop-skipped IP, 429 body + `Retry-After: 60`, `X-RateLimit-*` on limited routes, Redis failure fails open, in-process fallback. Assumption flagged `middleware.rs:31-32` (a route-limited route is not also charged to the default bucket; slowapi source not in repo). Other limiters: sticky-svc (`middleware.rs:139`), integrations-svc (`middleware.rs`), auth-svc (`ratelimit.rs`, `middleware.rs:286-288`), telemetry-svc (`ratelimit.rs`); notification-svc/messaging-svc keep Go limiter semantics (not audited here); billing none. None share slowapi key text.
3. **Missing:** bucket sharing (option B needs legacy-image Redis key capture — not done); owner-approved numbers; fail-closed export; confirmation of header contract; the stale doc text.
4. **Impact:** A = effective limit up to 2x during mixed rollout; B = exact sharing, couples to `limits` library internals, requires disposable Redis capture; C = temporary stricter Rust budgets on export/hide routes (owner supplies numbers). Fail-closed export changes availability under Redis outage.
5. **Recommendation:** C for the three task-svc per-route budgets, A elsewhere; fail-open as legacy unless export must fail closed; per-user else hop-skipped IP, `TRUSTED_PROXY_HOPS=1`.
6. **Cannot conclude:** that rollout limits are safe/identical; the slowapi default-bucket accounting; whether upstream (Caddy/nginx) limits are relied upon for billing.

### D-T1 — time-zone / DST library (entries 12 task-svc, 13 telemetry-svc, also 7 messaging-svc)
1. **Affected:** `resolve_deadline` (RELATIVE+DAYS, FIXED_TIME), recurrence `next_run` DAILY/WEEKLY/MONTHLY, creation of scheduled/recurring tasks, schedule worker; messaging recurring meetings/series; telemetry non-UTC `ROLLUP_TIMEZONE`.
2. **Rust today:** `task-svc/src/deadline_rules.rs:56-79` trait `TimeZoneResolver` + `UnconfiguredResolver` (every method returns `ZoneError::Unavailable`); wired at `task-svc/src/main.rs:113` (`Arc::new(UnconfiguredResolver)`). Behaviour: create/validate with a deadline rule -> **HTTP 501** "recurring deadline rules are not available in this service yet (owner decision D-T1...)" (`deferred.rs:538-543`, `create.rs:20,273,551,1008-1015` test); no UTC/fixed-offset stand-in (`deferred.rs:10-11`). Schedule worker: occurrences needing a zone "fail, roll back and park" (`schedule_worker.rs:15`, `:342`). messaging-svc: `main.rs:164-167` logs "recurring meetings are disabled" when `!store.zones.is_configured()`; recurring meeting requests answer 501/`NotImplemented` (`store/calls_meetings.rs:95`, `calls_api.rs:933`, `recurrence.rs:41`), TopUpDueSeries skipped (`calls_sweeper.rs:13,52`). telemetry-svc: any non-UTC `ROLLUP_TIMEZONE` => startup error (`config.rs:158-164`, test `:480-481`); only `UtcZone`/`FixedZone` (`reconcile.rs:393-416`). No tz crate (`jiff`, `chrono-tz`, `time`) in `Cargo.lock`.
3. **Missing:** the IANA/fold=0 resolver implementation, differential vs real `zoneinfo`, tz-data source choice; production `ROLLUP_TIMEZONE` value (unknown; not read).
4. **Impact:** A `jiff` = new crate + licence/advisory gate + differential suite over every zone/transition (gap resolves forward, ambiguity -> first occurrence); B `chrono-tz` = ties to D-C1/`chrono`; C PostgreSQL `AT TIME ZONE` = no crate but second-occurrence default needs correction layer + host tz-db version drift. Whichever: needs a dev host (`Cargo.lock` cannot be hand-edited with checksums).
5. **Recommendation:** A (`jiff`) with full zoneinfo differential; confirm `fold=0` is the contract; C acceptable only if a new dependency is refused.
6. **Cannot conclude:** that scheduled/recurring task and meeting behaviour is ported; that task-svc can serve the full legacy create contract; that telemetry-svc can start if production's `ROLLUP_TIMEZONE != UTC` (owner must state the value).

### D-C1 — `chrono` vs supply-chain gate (entries 6, 12, 13)
1. **Affected:** `deny.toml`/`tools/dev/audit.sh` policy wording; any calendar maths beyond PostgreSQL casts.
2. **Rust today:** `chrono` 0.4.45 in lock (`Cargo.lock:594`); direct dependents `integrations-svc/Cargo.toml`, `telemetry-svc/Cargo.toml` (grep `^chrono`), **not** task-svc/messaging-svc. `deny.toml:13` ignore reason still says "only through rskafka"; `tools/dev/audit.sh:16-23` fails unless the only dependent is `rskafka` => the gate as written fails on this tree (cannot be run: needs cargo). `time`/`jiff`/`chrono-tz` absent. Packet matches source.
3. **Missing:** policy decision; amended `deny.toml`/`audit.sh`; gate re-run.
4. **Impact:** A keep chrono + amend policy (no code change); B replace with `time`/`jiff` (new crate, change in two services, differential re-run on timestamp formatting); C hand-roll UTC formatting (no dependency, more code to verify).
5. **Recommendation:** A now; B together with D-T1 A.
6. **Cannot conclude:** supply-chain gate status ("green") — it is red-by-construction until amended and re-run (NOT VERIFIED — REQUIRES ISOLATED VALIDATION).

### D-I1 … D-I10 — integrations-svc accepted differences (entry 6)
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

### Region-bridge — migrate or retire (entry 9)
1. **Affected:** the entire entry; NATS mesh/gateway exposure, credentials/ACLs, monitoring, topic ownership; interacts with auth-svc routing package.
2. **Rust today:** nothing (Part A). Adjacent: auth-svc Rust routing consumer + capacity reporter exist (`auth-svc/src/routing_workers.rs`, `main.rs:126-132`). `bliss-kafka` could support the Kafka legs (`crates/bliss-kafka/src/{consumer,producer,partitioner}.rs`); NATS leg impossible without a new crate.
3. **Missing:** everything; NATS JetStream client dependency + review; two-cluster Kafka+JetStream acceptance environment.
4. **Impact:** Migrate (if mesh active) = new Rust NATS dependency, byte-identical stream/consumer configs (`CreateOrUpdateStream` updates in place), loop prevention + dedupe contracts, cutover region-wide with Go kept for rollback (cannot run both). Retire (if no use/plans) = removal of profile/overlay, gateway exposure, credentials, monitoring, `routing.events.v1`/`region-bridge-dlq` topic cleanup, and a decision on auth-svc multi-site features; irreversible before verifying consumers could strand routing updates. Evidence incomplete = keep Go, gate open.
5. **Recommendation:** do not retire and do not port until owner verifies active use (regions, peer/gateway config, task counts, consumer-group offsets, `routing.events.v1` throughput). Never widen beyond routing-directory data.
6. **Cannot conclude:** whether any production region runs the bridge; whether a second site is planned. Repository evidence (Part A) says "not in the audited prod stack" only.

### D-05 — authz fail-fast window default (all services using `bliss-authz`)
1. Affected: behaviour after a Redis failure: 1 s "degraded" window (503 for strict callers).
2. Rust today: enum `FailFastPolicy {ProbeAfterWindow (Go, default), RearmOnReject (Python)}` `crates/bliss-authz/src/lib.rs:120-131`, default `lib.rs:158`, rearm logic `:460`. `RearmOnReject` set by Python-replacing services: auth-svc `main.rs:69`, sticky-svc `main.rs:78`, task-svc `main.rs:85`, telemetry-svc `main.rs:169`, billing-svc `main.rs:103`, integrations-svc `main.rs:87`. Go-replacing services use default: messaging `auth.rs:13`, notification `main.rs:143-145`, ws-gateway `bin/ws-gateway.rs:1316`. Matches the register's claim.
3. Missing: owner confirmation only. 4. Impact: Python's policy keeps strict callers on 503 under steady traffic even after Redis recovers (documented at `lib.rs:127-129`); Go policy recovers. Default never admits a request Python refuses. 5. Recommendation: confirm default. 6. Cannot conclude: whether mixed-fleet 503 stickiness is acceptable.

### D-07 — `av` as integral float
Rust: `bliss-authz/src/lib.rs:414-417` accepts only integer `av >= 1` (floats like `2.0` => `missing_av`/stale) = Python behaviour. Go accepts. Auth-svc mints integers (`auth-svc-migration.md:11` DOC-ONLY) so impact moot for minted tokens. Missing: confirmation. Cannot conclude: whether any non-auth-svc issuer/test tokens use floats.

### D-08 / D-09 — chrono advisory status; BSL-1.0
D-08: see D-C1 (`deny.toml:13`, `audit.sh:16-23` stale; client is `rdkafka`, not `rskafka`). D-09: `deny.toml:27` `"BSL-1.0"` allow-listed. Missing: gate re-run on a dev host (needs cargo) — NOT VERIFIED. Impact: none known beyond gate status. Cannot conclude: supply-chain gate pass/fail.

### D-03 / D-04 — KEK backend; audit-role provisioning
D-03: Rust: auth-svc supports `kms`/vault-transit (`state.rs:56`), messaging supports Vault (`crypto_boundary.rs:9-10,31-65`); integrations-svc refuses non-`dev` (`config.rs:117-123`). Production value is in `.env.prod`/environment — not read; unknown. Aws-kms/gcp-kms fail closed (`crypto_boundary.rs:9-10`) like Go. D-04: `PROD/scripts/provision-audit-roles.sql` exists (read-only check of whether applied needs DB access: not done). Cannot conclude either; both are configuration questions the owner answers, not code.

### JWT `aud` policy
Rust: `bliss-auth/src/jwt.rs:134,177-179` — "decoder expects no audience, so any truthy `aud` is refused" (PyJWT parity); auth-svc mints no `aud` (`auth-svc/src/keys.rs:4,280`); billing doc `auth.rs:4` "No audience is checked". Legacy: Python verifiers call `jwt.decode(..., issuer=..., options={"require": [...]})` with no `audience=` (`services/auth-svc/app/security/auth_dep.py:121-127`, similarly billing/integrations/sticky `auth.py:87,114,110`); Go verifiers call `jwt.ParseString(..., WithIssuer, WithAcceptableSkew(30s))` with no audience option (`services/shared/jwtauth/jwtauth.go:82-87`; `services/ws-gateway/internal/auth/auth.go:118-124`). That PyJWT rejects an unexpected `aud` and Go jwx ignores it is library behaviour not verifiable in-repo (NOT VERIFIED). Consequence: Rust applies the Python rule to Go-replacing services (messaging, ws-gateway, notification-svc) too — differs only if a token ever carries `aud`; also Rust requires `sub`/`exp`/`iat` for all, while Go jwtauth requires only `exp` (`jwtauth.go:87`) — see BW2-03 unproven list. Missing: owner decision whether `aud` is validated at all (billing's signed-assertion option needs `aud=billing-svc`). Cannot conclude: final claim set per verifier.

### Q-* items (all open; "continues without" verified where noted)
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

### B.2 Cross-cutting observations
- Decision-driven code boundaries exist and are consistent with the register (billing `Store::begin`, notification `Access`, email `PgStore`, task/messaging `TimeZoneResolver`, integrations `legacy_exact`), i.e. flipping an answer is localized — but none of this code has been compiled or executed in this environment (all headers carry "written without a compiler").
- Stale documentation contradicting source: (a) D-06 packet / `task-svc/src/availability.rs:13` say no task limiter (source has one); (b) D-I6 says KMS provider absent from `bliss-crypto` (it exists); (c) D-01/D-02/BW2-03 "NOT_STARTED" status lines and `MASTER_TRACKER.md:106-107`, `MIGRATION_STATUS.md:45`; (d) register Q-STICKY-AUTH premise.
- Nothing reviewed decides, and nothing here recommends a different option than the existing recommendation; no owner answer to infer from.

### Audit limitations
Read-only; no compilation or execution; `analysis/d01-d02-security-model.md` read selectively (sections 0-1 fully); legacy library behaviours (PyJWT audience, jwx aud handling, slowapi keys, kafka-go hash) not verifiable from repo and flagged where relied on; production `.env.prod`, running containers, Kafka offsets and DB role attributes were deliberately not inspected.


## Per-entry owner-decision notes

### Entry 1 — auth-svc

#### Owner decisions touching this entry
- D-06 (open): sensitive limiter exact; default 120/min own keys; impact = mixed-rollout 2x ceiling, missing `Retry-After` on 2xx / different `X-RateLimit-Reset` value. Needs A/B/C choice.
- D-07 (confirm): `av` minted as integer only; verifiers (shared `bliss-authz`) reject `2.0`. Nothing missing.
- D-04 (open, config): `audit_append()` is the only write path; whether `provision-audit-roles.sql` ran in prod decides whether direct INSERT is still possible. Not determinable here.
- BW2-03 (open): auth contract ported unchanged (claims, kid, no aud, envelope encryption via `bliss-crypto`); no cutover sign-off.
- D-C1 (open): no date-time crate; timestamps formatted/compared in PostgreSQL (`dbx.rs`) — works only if the SQL renderings (`isoformat`, `iso_z`) match Python byte-for-byte; untested.
- D-10 / Kafka-client ADR deviation (memory note): auth-svc consumer + producer use `rdkafka` (librdkafka) via `bliss-kafka`; blocks cutover of consumers until ruled on.
- New decisions needed (not in register): (1) CAPTCHA renderer (choose crates: `image`/`png` + `ab_glyph`, or keep CAPTCHA on a legacy sidecar, or approve disabling), (2) ops-script/healthcheck cutover plan (F-auth-03), (3) org-slug transliteration (`deunicode`, doc diff #3), (4) acceptance of `EmailStr` rejection-text approximation.


### Entry 2 — billing-svc

#### Owner decisions touching this entry
* D-01 (open): implemented now = legacy behaviour with a localized `store/` boundary; missing = RLS/FORCE RLS, `org_id` on `credit_purchase_attempts`, outbox event classification, rate limiting, signed internal assertion, role split. Impact: Rust billing is not a security improvement over legacy and adds a startup refusal (F-02).
* Related owner questions not decided: D-01 q7 (internal token trust boundary), q4 (limiter numbers), retention exception.


### Entry 3 — Entry #3 doc-converter (Python, stdlib http.server)

#### Owner decisions touching this entry
None open. Open validation items: zip differential/fuzz, canary tests, large-file performance, CI run.


### Entry 4 — email-worker

#### Owner decisions touching this entry
D-02a (open): implemented = legacy global-key behaviour; missing = any RLS/org column/grant redesign, retention/org-delete policy. Open questions in `REQUESTS.md:62-70` (DLQ content allow-list, non-UUID wedge, privileged role, sslmode). Decision to add `lettre` (new dependency, cargo-deny review) is a prerequisite not recorded as an owner decision. Impact: email-worker cannot replace legacy regardless of D-02a.


### Entry 5 — graph-gw (Node/TypeScript, retained)

#### Owner decisions touching this entry
Q-GRAPHGW only (signed approval to retain). Without it: retained as-is, no work blocked. Cannot conclude "approved".


### Entry 6 — Entry #6 integrations-svc (Python/FastAPI)

#### Owner decisions touching this entry
D-I1..D-I10 all open (recommendations: accept Rust for I1-I5, I7, I8, I10; I6 depends on D-03; I9 owner choice). D-03 (production KEK backend) open. D-06 open. D-C1 chrono policy open (chrono used in finish.rs for the cookie expiry).


### Entry 7 — messaging-svc

#### Owner decisions touching this entry

| Decision | Implemented now | Missing / impact |
|---|---|---|
| BW2-03 (auth/crypto, OPEN) | Verifier and ciphertext envelope ported as-is behind `auth.rs` / `crypto_boundary.rs`; temporary `authdiag` logging kept | 401 root cause unproven, jwx-vs-PyJWT equivalence unproven, no Go<->Rust<->Python corpus run for this service, mixed-fleet lock-key divergence; blocks promoting messaging auth/cutover |
| D-T1 / D-C1 (time zones, chrono) | Recurrence engine written against a trait; no implementation or wiring | recurring meetings/series edit/top-up dead (F-MSG-01). The register's D-T1 row does not list messaging-svc as affected and option C semantics conflict with fold=0 first-occurrence |
| Q-RLS-WIDEN | Two-transaction workaround | consistency/security residue (F-MSG-09); needs `bliss-db` scoped widening or acceptance |
| Q-S3 (S3 + LiveKit-egress clients) | Refused at boot | S3 media and all recordings unavailable on Rust (F-MSG-02) |
| Q-BACKFILL | `backfill-threads` port is encryption-aware | owner to decide retirement; tool differs from Go by design (reads `MESSAGING_DATABASE_URL`) |
| Q-BILLING-ROLE class (privileged-role refusal) | `Refuse` outside development | production `messaging_user` BYPASSRLS status unverified; boot could refuse |
| D-06 (rate limits) | not applicable (token bucket, not slowapi) | shared Redis limiter request (`bliss-redis` EVAL) is still open (REQUESTS.md request 1) |


### Entry 8 — notification-svc

#### Owner decisions touching this entry
D-02b (open): implemented = legacy semantics behind `access.rs`/`repo.rs`; missing = any RLS policy, decision on cross-org visibility, token reassignment authorisation (if it must stay it needs a narrow operation), retention/org-delete scope per table. Impact: no security improvement; HTTP tenant scope is cosmetic until policies exist.


### Entry 9 — region-bridge (Go, no Rust)

#### Owner decisions touching this entry
Region-bridge migrate-or-retire (see Part B). Without it: nothing may be ported or retired. No other service depends on it (auth-svc's routing consumer is optional).


### Entry 10 — Entry #10 sticky-relay (Go to Rust)

#### Owner decisions touching this entry
D-10 (rdkafka unification) resolved in source; consequence: rerun parity (not done). No other.


### Entry 11 — Entry #11 sticky-svc (Python/FastAPI)

#### Owner decisions touching this entry
D-06 (rate-limit buckets) open; D-I7-class invalid UUID claim (REQUESTS.md Q4) open; tracing/OTel workspace decision open. Implemented now: legacy-like behaviour behind no switch. Missing: decision on 401-vs-500 for non-UUID claims.


### Entry 12 — task-svc

#### Owner decisions touching this entry
* **D-T1 (time zones)** — open. Implemented now: SCHEDULED creation, RECURRING without deadline rule, worker for RELATIVE minutes/hours, calendar maths (UTC). Missing: any recurrence deadline on create (501), DAYS/FIXED_TIME resolution in the worker. Impact: F-task-01/02 (feature loss; possible silent occurrence loss if Python-created rule rows exist).
* **D-06 (rate-limit compat)** — open; limiter shipped at legacy numbers (F-task-04). Impact: up to 2x per-caller budget in a mixed rollout, `/tasks/export` (5000-row decrypt) most relevant.
* **D-C1 (chrono)** — open; `calendar.rs` hand-written date arithmetic stands in (720 lines, own unit tests, never run).
* Not on the register but relevant: DATA_KEK_PROVIDER=kms refusal (Q for owner), outbox plaintext purge (F-task-08).


### Entry 13 — telemetry-svc

#### Owner decisions touching this entry
* **D-06** open: limiter shipped at legacy numbers (above). **D-C1** open: chrono used directly in 27 places; `audit.sh`/`deny.toml` gate wording stale, CI audit step expected to fail. **D-T1** open: only affects `ROLLUP_TIMEZONE != UTC` (service refuses to start; production value unknown). **Q-TELEM**: answered by the repo itself (feature removed 2026-09-07); the owner should confirm and retire `otel-collector.yaml` activity pipeline, `ingest_tokens`, orphan tests. **Q-LEGACY-FLAWS** (purge omissions): should be decided before cutover because it is a retention/erasure issue (F-telem-01). **Q-OTEL**: tracing spans not exported. No decision currently blocks any of the 10 live routes except D-T1 for non-UTC deployments.


### Entry 14 — ws-gateway

#### Owner decisions touching this entry
Not read in full (OWNER_DECISIONS_REGISTER.md not opened); items surfaced by the source that need an owner decision: remove production refusal (`bin:1269`), whether refusing to boot without a push signing key when advertising an address is acceptable (F-ws-05), Redis Cluster client (D-I?/REQUESTS.md #2), OTel (D-I8 per docs), HTTP timeouts/recoverer design. Impact: none can be closed by source reading; gateway stays non-deployable until compile + differential + these.

---------------------------------------------------------------------------------------------------


### Entry 15 — delivery-svc

#### Owner decisions
Cluster client, OTel (D-I8), Kafka consumer knob for `max.poll.interval.ms` (REQUESTS.md #1), `is_rejected` classification (REQUESTS.md #3). Impact: dual-run with Go delivery-svc remains unproven (byte-compat claim #4 never executed); until then run Rust in a separate consumer group/Redis namespace only.

---------------------------------------------------------------------------------------------------


---

## Merged record: CROSS_SERVICE_ARCHITECTURE_AUDIT

> **Former file:** `docs/migration/rust/analysis/CROSS_SERVICE_ARCHITECTURE_AUDIT.md` (last modified 2026-11-25, SHA-256 `899f08974af20acc…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Shared crates, messaging (Kafka), authentication, data and operational architecture.

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---
## Lead summary

1. **Shared crates are mostly a faithful port of the legacy libraries** (`bliss-auth`, `bliss-authz`, `bliss-internal-auth`, `bliss-crypto`, `bliss-observability`, `bliss-db`), with executed evidence from 2026-11-17/18 for most; the defects are at the edges: Kafka (TLS property, blocking metadata fetch per publish, async commits, null keys), Redis (no cluster client, TLS never run), outbox (five copies of the drain loop with constant drift: 900,000 vs 1<<20 bytes, dead pool-owning API dead-letters after 8 attempts instead of 600).
2. **Partitioner finding (FNV vs Murmur2):** *Go-replacing* producers (sticky-relay, messaging, notification, ws-gateway park/delivery) must use kafka-go `Hash{}` (FNV-1a) — legacy sets `Balancer: &kafka.Hash{}` explicitly, so the kafka-go default (round-robin) does not apply. *Python-replacing* producers (task, billing, sticky-svc, integrations, auth, email-worker DLQ) must use Murmur2 — aiokafka 0.12.0 `DefaultPartitioner`, no `partitioner=` override anywhere. Every Rust producer site selects accordingly (table in §2.3). Source-level equivalence is assertable; broker-level is not (no real-aiokafka run, no rdkafka explicit-partition run, no TLS). The default of `KafkaPublisher::new` is the Go hash — a trap for future Python-replacing services.
3. **No OpenTelemetry anywhere** (0 hits in any manifest or lock).
4. **Operational architecture:** Python-shaped ops wiring (healthchecks, scripts, runbooks) for auth, billing, email, notification, messaging, ws-gateway; ws-gateway image has no HEALTHCHECK/EXPOSE and no compose overlay; auth-svc has no overlay.
5. **Concurrent-session artefacts:** ws-gateway crate was edited by two sessions on 2026-11-23; lib/module and cross-crate reference checks found no dangling modules (28 modules, 72 references resolve), but stale comments/docs contradict code (e.g. `route_consumer.rs` header says broadcast is not implemented; it is in `fanout.rs`).

---


### 0. Executive summary (top findings)

| # | Sev | Finding |
|---|---|---|
| X-01 | **Critical (build)** | `Cargo.lock` is corrupt: 27 duplicate `[[package]]` entries (23 name+version pairs appear 2-3 times), 58 dependency references point at versions that are not in the file, and 3 crates are locked at versions that violate their Cargo.toml requirement (`base64 0.23.1` vs `"0.22"`, `getrandom 0.4.3` vs `"0.3"`, `nix 0.32.0` vs `"0.30"`). Every `cargo ... --locked` (all 12 Dockerfiles, CI) is expected to be rejected by Cargo. The docs' "static lock check: 0 problems" only compared names. |
| X-02 | **High (functional)** | `bliss-kafka/src/security.rs:148` sets `ssl.minimum.tls.version`, which is not a librdkafka 2.12.1 property (absent from the `rdkafka_conf.c` property table shipped in the registry cache). With `KAFKA_SSL_CA_LOCATION` set, `ClientConfig::create()` should fail -> every Rust producer/consumer reports "invalid kafka producer/consumer configuration". Never exercised (no TLS test exists). |
| X-03 | **High (evidence)** | All Kafka broker/partition evidence (`evidence/phase0/kafka-broker-tests.txt` 2026-11-18T06:13Z, sticky-relay system parity) predates the rskafka -> rdkafka swap and the producer rewrite; docs admit it (`MIGRATION_STATUS.md:65,119`). No broker-level evidence exists for Murmur2 at all. |
| X-04 | Medium | Supply-chain gate is red by construction: `tools/dev/audit.sh:19` requires chrono's only dependent to be `rskafka` (no longer in the lock; dependents are integrations-svc and telemetry-svc); `deny.toml:13` and `.cargo/audit.toml:9` carry the stale reason. CI job `checks` would fail on `audit.sh`. |
| X-05 | Medium | `ws-gateway/src/frames.rs:138` has a production `.expect()`; workspace lint is `warn` (`Cargo.toml:94-96`) and CI runs clippy `-D warnings`, so the `checks` job fails. README claims these are "denied". |
| X-06 | Medium | Redis Cluster is not supported by `bliss-redis` (single-node `redis::Client`). Legacy Go (messaging-svc x2, ws-gateway) builds a `ClusterClient` when `REDIS_URL` has >1 comma-separated URL. Rust ws-gateway/delivery-svc refuse to start; messaging-svc silently uses the first URL. Production compose is single-node, so impact is latent. |
| X-07 | Medium | CI has never run; only doc-converter and sticky-relay images + 4 shared-crate suites are in the workflow. 9 services have DB/Redis/Kafka suites (`run-*.sh`) that CI never calls, and auth-svc/messaging-svc have no DB/Redis/Kafka suite at all. |
| X-08 | Medium | Outbox drain loop is implemented 5 times (bliss-outbox-worker, sticky-svc, integrations-svc, auth-svc, messaging-svc) with divergent constants/semantics; `bliss-outbox` has an unused pool-owning `Outbox` API with different semantics (dead-letter at 8 attempts, 900_000-byte limit) and no DB test suite. |
| X-09 | Medium | Local fixed-window rate limiter copy-pasted in task-svc, sticky-svc, integrations-svc (identical), plus telemetry-svc/auth-svc/messaging-svc variants; no shared crate; copies without a hard map cap. |
| X-10 | Medium | No OpenTelemetry anywhere (0 crates in Cargo.toml and Cargo.lock). Go services (messaging/notification/ws-gateway) and Python services exported OTLP spans; Rust exports nothing. 3 services mint a `traceparent` header that references a trace that is never exported. |
| X-11 | Low-Med | Partitioner: source-level equivalence CAN be asserted for every producer site (table in section 2); two small behavioural deltas (null key -> empty key in outbox-worker, email-worker DLQ, notification DLQ). |

---


### 1. Shared crates audit (13 crates)

Sizes/tests (non-test src has 0 `unwrap/expect/panic/todo/unimplemented/unsafe` in all 13 crates — script output). All 13 crates use `[lints] workspace = true`, `edition/rust-version/version/publish` from workspace.

| Crate | LOC | #[test]+async | #[ignore] | Legacy counterpart | Evidence (latest) |
|---|---|---|---|---|---|
| bliss-auth | 1630 | 14 | 1 | `services/shared/jwks_auth` (py), PyJWT verify in each Py svc; Go `shared/jwtauth` | 11-18 live replay 1,238 cases vs real sticky-svc `verify_bearer` (auth-live-tests.txt) |
| bliss-authz | 949 | 8 | 2 | `shared/authz_version` (py), `shared/authzver` (go) | 11-18 5,336 cases vs Python guard (authz-live-tests.txt) |
| bliss-config | 950 | 17 | 0 | pydantic-settings + Go env parsing | 11-18 workspace run (12 matrix + 5 unit) |
| bliss-crypto | 4981 | 78 | 1 | `auth-svc/app/crypto.py` | 11-17 interop both directions (crypto-interop.txt) |
| bliss-db | 2005 | 32 | 0 | SQLAlchemy pool / pgx pool, RLS GUCs | 11-17/18 real PG17 (postgres-suites*.txt) |
| bliss-error | 643 | 10 | 0 | FastAPI error envelopes | 11-18 workspace run |
| bliss-http-metrics | 401 | 7 | 0 | prometheus-fastapi-instrumentator | **none** (not in any evidence file) |
| bliss-internal-auth | 115 | 3 | 0 | `shared/internal_auth`, `shared/internalauth` | 11-18, 2,324 pairs vs both legacy impls |
| bliss-kafka | 1498 | 24 | 10 | `shared/kafkaauth` (go), `kafka_security`+`kafka_lazy_producer` (py) | 11-18, **pre-rdkafka** |
| bliss-observability | 1388 | 21 | 0 | Go slog / structlog / Prom text | 11-18 goldens |
| bliss-outbox | 361 | 3 | 0 | `shared/outbox_dlq`, per-svc outbox | **none** (not in workspace-tests.txt; no tests dir) |
| bliss-outbox-worker | 338 | 2 | 0 | `app/outbox.py` pollers | **none** |
| bliss-redis | 974 | 6 | 7 | redis-py / go-redis | 11-18 6 live; source changed after (TLS `open_with_tls`, 2026-11-23 05:52, "written without a compiler") |

Evidence is not bound to a source hash (no file in `evidence/phase0` records a tree hash); all crate files carry the copy mtime 2026-11-23 05:33, so "unchanged since evidence" cannot be shown. Files demonstrably changed after the freeze: `bliss-kafka/src/{partitioner,producer}.rs` (08:25), `bliss-redis/src/lib.rs` + Cargo.toml (05:52), `bliss-outbox-worker/src/lib.rs`.

#### 1.1 bliss-auth (`crates/bliss-auth`)
- JWT: EdDSA only (`jwt.rs:203-205` alg must equal `"EdDSA"`; `none`/HS*/RS* refused), ring Ed25519 verify, 64-byte signature check, canonical base64url, `crit`/`b64` handling, `iss` exact match, `exp/iat/nbf` with 30 s leeway, any truthy `aud` refused (`jwt.rs:~170`), `sub` and `jti` must be strings. Requires `sub, exp, iat` (PyJWT-derived).
- Deliberate deltas from Python: stricter (documented). **Delta vs Go jwtauth** (`services/shared/jwtauth/jwtauth.go:70-78`): Go (jwx) requires `exp` and non-empty `sub` + `org_id`, does NOT require `iat`, ignores `aud`, accepts any alg matching a JWKS key. Rust applies the Python rule to the Go services (messaging, notification, ws-gateway) too. Tokens minted by auth-svc carry `iat`/no `aud`, so no live regression expected; `aud` decision is open (OWNER BW2-03). Info.
- JWKS cache (`jwks.rs`): single-flight (state mutex held across fetch+retries), 300 s TTL, 10 s kid-miss cooldown, breaker 5/30 s, only OKP/Ed25519 with kid+x, refresh replaces key set, failed refresh keeps old keys. Matches `jwks_auth.py`. Gap kept from legacy: **no response-size cap** on the JWKS body (`jwks.rs` `resp.json::<Value>()`), 3 s timeout only (Low, legacy-preserved). `kid` of non-string truthy type -> no key (Python raises -> 500) — stricter.
- `resolve()` no-kid path: resolves only when exactly one key (legacy-identical).
- Evidence 11-18 predates bliss-redis TLS edit; guard path through `bliss-authz` -> `bliss-redis` changed since.

#### 1.2 bliss-authz
Port of `authz_version.py` + Go `authzver`: `authz:v:{uid}`, `authz:ready` sentinel, `orgsusp:{org}`; one MGET; fail-closed 503 for org_admin/unsafe methods; member GET degraded-allow. Matches docs; fail-fast policy D-05 open (Python re-arm vs Go none). `AUTHZ_REDIS_URL`/`REDIS_URL`/`TB_ENV` read at `lib.rs:189-206`; production without Redis URL refuses to start (matches Go `NewVerifier`). MGET across 3 keys is not cluster-safe (CROSSSLOT) — see section 3.

#### 1.3 bliss-internal-auth
Constant-time (`subtle`), empty expected/provided -> false, length mismatch early-exit (same as `compare_digest`/`ConstantTimeCompare`). Behaviour preserved (`src/lib.rs:25-32`). Python encodes both to UTF-8 bytes; Rust compares `as_bytes()` of `&str` — same.

#### 1.4 bliss-config / bliss-error / bliss-observability / bliss-crypto / bliss-db
- Evidence-backed parity claims (real Go binary under 85/179 envs, pydantic 19,607 strings, slog/structlog byte-for-byte). Read: none found contradicting. NOT re-verified; evidence date 11-17/18 vs tree at 11-23.
- bliss-db: GUCs `app.org_id`, `app.user_id`, `app.bypass_rls` set with `set_config(..., true)` (tx-local) (`tx.rs:64,70,79`); `begin_system` gated by cargo feature `system-scope` (`lib.rs:21`, `tx.rs:30,77`); every consumer that calls `begin_system` enables it in its own Cargo.toml (checked: auth, billing, email-worker, integrations, messaging, notification, sticky-svc, task, telemetry, outbox-worker). Pool: 10 conns, 30 s acquire, `statement_timeout` 30 s (`config.rs:69-72`) = legacy. `bliss-crypto` `postgres` feature wiring OK (`Cargo.toml:15,33-34`).
- sqlx workspace features `runtime-tokio, tls-rustls-ring-native-roots, postgres, uuid` (`Cargo.toml:59`): `serde_json::Value` binds are fine because `sqlx-postgres` depends on `sqlx-core` with `features=["json"]` (registry `sqlx-postgres-0.8.6/Cargo.toml:167-169`); the docs' "sqlx without json" risk is unfounded. No `chrono/time/decimal` sqlx bindings exist in source (grep) — OK.
- `bliss-http-metrics/src/size.rs` (163 lines) is **orphaned**: not declared by any `mod` (`lib.rs` has only `pub mod go` and `mod tests`), `lib.rs:17` says "NOT ported", yet `size.rs` documents itself as wired via `crate::render`. Dead, never compiled. Docs (`UNVALIDATED_SOURCE_CHANGES.md`) acknowledge it. Info.

#### 1.5 bliss-kafka (producer/consumer/security)
- `producer.rs`: lazy `FutureProducer`; config `acks=all`, `enable.idempotence=true`, `compression.type=none`, `message.timeout.ms=10000`, `socket.timeout.ms=10000` (`:48-51`, duplicated at `:93-96` in `client_id()` which rebuilds a second producer). Matches `kafka_lazy_producer.py` (acks all + idempotence) and kafka-go `RequireAll`.
  - **F-K1 (Medium, ops/perf)**: `partitions()` (`:114-141`) calls blocking `client().fetch_metadata(topic, 10 s)` inside an `async fn` on every `publish`; and `flush()` (`:207`) is sync. A metadata round trip per outbox row (KafkaPublisher publishes one message per call) and up to 10 s of blocked tokio worker thread when the broker is slow. No `spawn_blocking`. Legacy clients cache metadata.
  - `Message.key: Vec<u8>` — **no null-key representation**. Every record is sent with a non-null (possibly zero-length) key (`FutureRecord::key(&[])`). Legacy: aiokafka `key=None` -> random partition; kafka-go nil key -> round-robin.
  - Sequential awaits per message (no batching) — throughput only.
- `consumer.rs`: `enable.auto.commit=false`, `enable.auto.offset.store=false`, `session.timeout.ms=10000`, `auto.offset.reset` earliest default; **`commit_offset` uses `CommitMode::Async`** (`:~140`): the `Result` only reflects enqueue; commit errors are invisible (legacy Python `await consumer.commit()` / kafka-go `CommitMessages` are synchronous). No `max.poll.interval.ms` override (default 5 min; `ws-gateway/src/route_consumer.rs:32` already flags a known difference). No rebalance handling. Low-Med, NOT VERIFIED.
- `security.rs`: mapping of `KAFKA_SECURITY_PROTOCOL`/`KAFKA_SASL_*`/`KAFKA_SSL_CA_LOCATION` with Go error strings (179-env matrix, `tests/kafkaauth_matrix.rs`, passed 11-18 pre-rdkafka). **F-K2 (High)**: `security.rs:146-150` `config.set("ssl.minimum.tls.version","TLSv1.2")` — property does not exist in librdkafka 2.12.1 (`rdkafka-sys-4.10.0+2.12.1/librdkafka/src/rdkafka_conf.c` lists `ssl.cipher.suites`, `ssl.curves.list`, `ssl.ca.location`, `ssl.endpoint.identification.algorithm`, … no min-version property). librdkafka rejects unknown properties at `rd_kafka_conf_set`, so `config.create()` returns an error and `Producer.config_error` makes every publish fail (and `Consumer::with_offset_reset` returns Err). Triggered only when a CA path is configured (private-CA SASL_SSL/SSL). Current prod compose has no `KAFKA_SECURITY_PROTOCOL` in the visible file (plaintext internal Kafka) so latent, but any TLS rollout breaks. No test builds a client with a CA (broker suite covers PLAINTEXT + SASL_PLAINTEXT only; docs: "TLS handshake … remain required"). Also when no CA is set the TLS 1.2 floor of the Go config is not expressed at all (OpenSSL default).
  - Secrets: `sasl.password` passed via `ClientConfig` (not logged here; `SecurityConfig` Debug impl not checked — NOT VERIFIED).
- `ssl-vendored` + `cmake-build` (`Cargo.toml:29` workspace rdkafka) builds OpenSSL and librdkafka from source (needs cmake, C/C++ compiler, perl, make). Dockerfiles install `cmake pkg-config libssl-dev libsasl2-dev libzstd-dev zlib1g-dev libcurl4-openssl-dev` only; g++/make/perl come from the `rust:trixie` (buildpack-deps) base — implicit. Runtime image installs `libsasl2-2` (sasl2-sys links dynamically); no `libssl` needed (vendored). NOT VERIFIED.
- Lock also contains `aws-lc-rs/aws-lc-sys` (via rustls default features, needs cmake) alongside `ring` (explicit in bliss-redis `Cargo.toml:12`, sqlx, auth-svc, ws-gateway, notification-svc). With both rustls providers compiled, `rustls::ClientConfig::builder()` panics unless a process default is installed; only `bliss-redis/src/lib.rs:73` installs it (inside `Redis::open`). auth-svc's own `redis::Client` (`auth-svc/src/redisx.rs`, `rediss://` per `docker-compose.prod.yml:611`) relies on that having run first (**F-K3, Low-Med, NOT VERIFIED**: fragile init-order dependency).

#### 1.6 bliss-outbox / bliss-outbox-worker
- `OutboxTx` (used by workers): advisory xact lock `pg_try_advisory_xact_lock(hashtext($1)::bigint)`, claim `ORDER BY created_at, id ... FOR UPDATE SKIP LOCKED`, quarantine-oversize, record failure with `max_attempts` — mirrors legacy `outbox_dlq` (limit `1<<20`, 600 attempts).
- **F-O1 (Medium, parity)**: constants disagree inside the same crate pair: `bliss-outbox/src/lib.rs:11` `DEFAULT_MAX_PUBLISH_BYTES = 900_000` vs `bliss-outbox-worker/src/lib.rs:41` `1 << 20` and legacy `services/shared/outbox_dlq/outbox_dlq.py:66` `1 << 20`. sticky-svc overrides to `1<<20` (`sticky-svc/src/app.rs:690`); anything using the bliss-outbox default is at 900_000.
- **F-O2 (Medium)**: the pool-owning `Outbox` API (`lib.rs:~160-330`) is dead code with different semantics: `record_publish_failure` dead-letters at `attempts >= 8` (`:307`), `claim` omits `id` tiebreak, `quarantine_oversize` writes fixed text. Nothing in the workspace calls it (grep: only `OutboxConfig`/`OutboxTx`/consts used). A future caller silently gets 8 attempts instead of 600.
- **F-O3 (Medium, dup)**: the loop exists in 5 variants: `bliss-outbox-worker` (task-svc, billing-svc, notification-svc), `sticky-svc/src/workers.rs`, `integrations-svc/src/workers.rs`, `auth-svc/src/events.rs`, `messaging-svc/src/outbox_poller.rs` (Go-poller port). Header comment (`outbox-worker/src/lib.rs:6-8`) names only two copies. Each independently re-states `MAX_PUBLISH_BYTES/ATTEMPTS` (auth-svc `events.rs:47-48`, integrations `workers.rs:27-28`).
- Payload bytes: worker publishes `payload.to_string()` (compact serde_json, UTF-8) (`outbox/src/lib.rs:122`), legacy Python re-serializes with `json.dumps` default separators + `ensure_ascii`, Go publishes PG jsonb text. Semantically equal JSON; byte-different on the wire and in the oversize measurement. Low, NOT VERIFIED consumer impact.
- `kafka_key NOT NULL` in all legacy outbox tables (migrations: task `001_init.sql:47`, billing `0001:159`, sticky `005_outbox.sql:16`, integrations `0001:128`, auth `0001:83`), so `unwrap_or_default()` at `outbox-worker/src/lib.rs:253` is unreachable in practice (Info).
- `KafkaPublisher` holds a tokio `Mutex` across `producer.publish().await` (`:89`) -> all topics serialized; plus F-K1. Behavioural parity with the legacy single-threaded drain, but throughput lower.
- Evidence: none for either crate (`workspace-tests.txt` lists neither; `bliss-outbox` has no `tests/`, docs call it "FOUNDATION IN PROGRESS … requires a real database suite", yet 5 services use it).

#### 1.7 bliss-redis
See section 3. Additional: commands limited to what legacy exercised; hard 250 ms connect/response timeout for all (including pipelines — ws-gateway delivery bins override to 1 s connect, `delivery-svc.rs:~103`); no retries; Lua via `redis::Script` (EVALSHA/EVAL fallback); pub/sub `Subscription` on a dedicated connection (`lib.rs:780-809`) with no auto-reconnect (callers must). `tls-rustls-insecure` is compiled into every service (`Cargo.toml:11`); `REDIS_TLS_SKIP_VERIFY` honored in ws-gateway (Go parity), production-reachable by env (Low).

#### 1.8 Duplicate implementations across services (grep evidence)
| Concern | Where | Notes |
|---|---|---|
| JWT verification | single: `bliss-auth` (+ `auth-svc/src/security.rs:83` calling `bliss_auth::jwt::decode`; `ws-gateway/src/claims.rs` derives from verified map) | **No second verifier found**; good. |
| Rate limiter | `task-svc/src/middleware.rs:68-93`, `sticky-svc/src/middleware.rs:20-48`, `integrations-svc/src/middleware.rs:20-48` (identical: `HashMap<String,(window,count)>`, `retain` only when `len>4096`, no hard cap), `telemetry-svc/src/ratelimit.rs`, `auth-svc/src/ratelimit.rs` (MAX_BUCKETS 100_000), `messaging-svc/src/middleware.rs:187-262` (sharded, evicting), `ws-gateway/src/frames.rs` (`buckets.clear()` when full, `:127`) | Local fallback only used when Redis absent; within one window the map is unbounded (key includes client IP; spoofable if trust-hops misconfigured). D-06 slowapi bucket compatibility open. Medium/Low. |
| Outbox drain | see F-O3 | |
| structlog layer | `sticky-svc/src/structlog_layer.rs` == `integrations-svc/src/structlog_layer.rs` (diff = 4 lines, name only) | `bliss-observability` has the formatter but no `tracing` layer |
| traceparent | `sticky-svc/src/trace.rs` == `integrations-svc/src/trace.rs` (0-line diff); `telemetry-svc/src/trace.rs` variant | |
| test harness | `tests/postgres.rs` in 7 services (1615 lines) | |
| redis commands | `auth-svc/src/redisx.rs` (own `redis` dep for publish/script/SCAN/pipeline) | REQUESTS.md asks to move to bliss-redis |
| healthcheck | each main.rs implements `healthcheck` subcommand | fine |

Unbounded resources: 1 `unbounded_channel` (`ws-gateway/src/bin/ws-gateway.rs:594`, worker->socket out queue; slow client can grow memory — NOT VERIFIED whether backpressured upstream); JWKS body uncapped; local limiters as above. Error handling: libs return `Result`; no `unwrap`/`panic` in production code except `ws-gateway/src/frames.rs:138` `.expect("inserted above")`.

---

### 2. KAFKA PARTITIONER DEEP CHECK

#### 2.1 Algorithm correctness (source level)
`crates/bliss-kafka/src/partitioner.rs`
- **kafka-go `Hash{}` (v0.4.48 per every legacy go.mod: `services/{sticky-relay,messaging-svc,notification-svc,ws-gateway,region-bridge}/go.mod`, `shared/kafkaauth/go.mod:5`)**: FNV-1a 32 (`0x811c9dc5`, prime `0x01000193`, xor-then-multiply) `:9-16`; `int32(sum) % int32(n)`, negate if negative (`:20-27`, `wrapping_rem`). Matches kafka-go's documented Sarama-compatible logic (`Hash.Balance`: `partition := int32(hasher.Sum32()) % int32(len(partitions)); if partition < 0 { partition = -partition }`; nil key -> round-robin). I cannot read kafka-go source on this host (not in a module cache — `find` found none); statement is from the library's known code plus the Go oracle below.
- Go oracle: `sticky-relay/tests/legacy_parity.rs:195` compares `hash_partition` to golden placements generated by the real Go package (`tests/oracle_go`, 1,612 keys x 21 partition counts = 33,852 placements, docs `sticky-relay-migration.md:30`). `hash_partition` is byte-identical to the 11-23 05:33 freeze (diff of freeze vs now shows only additions) so the golden result transfers to the function (executed 2026-11-18, `workspace-tests.txt` sticky-relay `legacy_parity` 7 passed).
- Unit test `negative_hashes_are_negated_not_wrapped` (`:112-117`) is self-referential (compares with its own expression) but FNV vectors are the published reference (`a`->0xe40c292c, `foobar`->0xbf9cf968 — I re-computed both).
- **Murmur2** (`:50-84`): seed `0x9747b28c ^ len`, m=`0x5bd1e995`, r=24, little-endian 4-byte blocks, tail switch (3/2/1 bytes xor, multiply by m after tail byte 0), final `h^=h>>13; h*=m; h^=h>>15`, logical u32 shifts, returns signed i32. I re-implemented the Java `Utils.murmur2` independently in Python and obtained identical values for all five vectors in the Rust test (`"21"` -973932308, `"foobar"` -790332482, `"abc"` 479470107, `"a-little-bit-long-string"` -985981536, `"a-little-bit-longer-string"` -1486304829) plus Kafka's long vector (`lkjh234lh9fiuh90y23oiuhsafujhadof229phr9h19h89h8` = -58897971, not in the Rust test). `murmur2_partition` = `(murmur2 & 0x7fffffff) % n` (`:87-91`) = Kafka `Utils.toPositive` + aiokafka `DefaultPartitioner` (`idx = murmur2(key); idx &= 0x7fffffff; idx %= len(all_partitions)`). The two UUID-key partition expectations in `murmur2_partitions_match_aiokafka_for_known_uuid_keys` (`:140-145`: (2,11), (1,1)) I reproduced with my Python port; they are NOT derived from a real aiokafka run (no aiokafka on host; docs `UNVALIDATED_SOURCE_CHANGES.md` "verified in an independent Python port, Rust never compiled").
- Null key: aiokafka `DefaultPartitioner` -> `random.choice(available)`; kafka-go -> round-robin. Rust has no null-key path (see 2.4). Empty string vs None distinction lost.
- Explicit-partition send: `FutureRecord::partition(p)` bypasses librdkafka's own partitioner; partition count taken from fresh metadata per publish (`producer.rs:114-141`), assumes ids `0..n-1` (same assumption as legacy partition lists sorted).

#### 2.2 Legacy producers (read from source)
- **Go (all `kafka.Hash{}`, kafka-go v0.4.48; `Balancer` set explicitly, so the unset default (RoundRobin in v0.4.x `Writer`) does not apply):** `sticky-relay/internal/emit/producer.go:102-109` (key = assignee id `:85`, RequireAll, BatchTimeout 50 ms); `messaging-svc/internal/kafka/outbox.go:103-118` (key `[]byte(r.Key)` `:346`); `notification-svc/internal/outbox/outbox.go:56-65` (key `:189`) and DLQ writer `notification-svc/internal/consumer/consumer.go:108-116` (key = original `m.Key`, may be nil -> round-robin `:302`); `ws-gateway/internal/durable/park.go:132-140` (key `:206`); `region-bridge/cmd/bridge/main.go:201-226` (retained Go, not ported). No `Murmur2Balancer`/`CRC32Balancer`/LeastBytes anywhere (`grep Balancer` over all `*.go`).
- **Python (aiokafka==0.12.0 in 8 requirements files; no `partitioner=` argument anywhere — `grep partitioner` over `services` = 0):** default `DefaultPartitioner` = murmur2. Producers: `shared/kafka_lazy_producer` (acks=all, idempotence on) used by task/billing/sticky/integrations pollers (`key=row.kafka_key` via `key_serializer` that encodes str / passes None); `auth-svc/app/events/poller.py:222-224` (`key=row.kafka_key.encode()`); `email-worker/app/worker.py:143` + `relay_consumer.py:295` plain `AIOKafkaProducer(bootstrap, **security)` (no acks/idempotence args, default acks=1) and DLQ sends **without a key** (`worker.py:661-665`, `relay_consumer.py:1157-1161`). telemetry-svc has no producer.

#### 2.3 Rust producer sites vs legacy
| Rust site | Partitioner in Rust | Legacy producer / partitioner | Equivalent? |
|---|---|---|---|
| `sticky-relay/src/emit.rs:88` (`Producer::new(..).client_id`) | default `KafkaGoHash` | Go `Hash{}` (producer.go:106) | **Yes (source + Go oracle + old/new broker parity, pre-rdkafka)** |
| `messaging-svc/src/outbox_poller.rs:199` | default Hash | Go `Hash{}` (outbox.go:107) | Yes (source) |
| `ws-gateway/src/park.rs:209` (delivery-svc park) | default Hash | Go `Hash{}` (park.go:136) | Yes (source) |
| `notification-svc/src/main.rs:157` -> `bliss_outbox_worker::KafkaPublisher::new(..)` (no `.partitioner`) | default Hash | Go `Hash{}` (outbox.go:60) | Yes (source) |
| `notification-svc/src/consumer.rs:799` DLQ `Producer` | default Hash | Go `Hash{}` (consumer.go:113), key = original (nil->round-robin) | Yes for keyed; **null key -> empty key** (`consumer.rs:882` `unwrap_or_default`) |
| `task-svc/src/main.rs:171-176` (outbox-worker) | `.partitioner(Murmur2)` | aiokafka default | Yes (source) |
| `billing-svc/src/main.rs:128-137` (outbox-worker) | Murmur2 | aiokafka default | Yes (source) |
| `integrations-svc/src/workers.rs:76-83` | Murmur2 | aiokafka default | Yes (source) |
| `sticky-svc/src/workers.rs:225-232` | Murmur2 | aiokafka default | Yes (source) |
| `auth-svc/src/events.rs:156-159` | Murmur2 | aiokafka default | Yes (source) |
| `email-worker/src/dlq.rs:100` | Murmur2 | aiokafka, **key=None** | Partition choice differs by design: legacy random, Rust deterministic hash of `eventId` (`worker.rs:539-541`, `relay.rs:870-871`); record gains a key legacy did not have. Low. |
| `crates/bliss-outbox-worker` default (no override) | Hash | n/a | Any new service using `KafkaPublisher::new` defaults to the Go hash, even if its legacy was Python — **default is a trap** (Info; each current Python-svc caller overrides explicitly; verified for task, billing; integrations/sticky/auth use own loops). |
| `ws-gateway/src/bin/outbox-redrive.rs`, `delivery.rs` | consumers only (rdkafka direct, no producer) | n/a | n/a |
| `telemetry-svc`, `doc-converter` | no Kafka producer | n/a | n/a |
`grep Producer::new|FutureProducer|BaseProducer|ThreadedProducer` over the workspace finds no producer construction outside `bliss-kafka` (other than tests/doc comments). Every site therefore passes through `Producer::publish*`, which always sets an explicit partition.

#### 2.4 Behavioural deltas
1. Null key: `Message.key: Vec<u8>` — legacy None-key records (email-worker DLQ; notification DLQ of key-less poison; outbox `kafka_key` is NOT NULL so n/a) become keyed with a zero-length or eventId key (Low).
2. Python `email-worker` producers use default acks (aiokafka 0.12 default `acks=1`) and no idempotence; Rust uses acks=all + idempotence for all (stricter, Info).
3. Per-publish metadata fetch (F-K1).
4. Compression: none both sides. `message.timeout.ms=10000` vs kafka-go `WriteTimeout` 10 s (ws-gateway) / default.

#### 2.5 Verdict
- **Source-level equivalence CAN be asserted** for every producer site: FNV-1a/kafka-go-Hash (Go oracle 33,852 placements, unchanged function) and Murmur2/aiokafka (independent re-implementation matches Kafka's published vectors, `&0x7fffffff % n`, UTF-8 key bytes as `key_serializer` produces).
- **Broker-level evidence**: (a) `bliss-kafka` `plaintext_publish_lands_on_the_kafka_go_partition_in_order` passed 2026-11-18 (`kafka-broker-tests.txt`) but compares against the Rust `hash_partition` (self-referential) and ran on the pre-rdkafka client; (b) sticky-relay old(Go)-vs-new system parity 26/26 + 9/9 compares real kafka-go partitions with Rust's on a real broker — the only true cross-implementation broker evidence, also pre-rdkafka; (c) **none** for Murmur2 against a real aiokafka producer, none for any Rust service producing through rdkafka with an explicit partition, none for TLS. `NOT VERIFIED — REQUIRES ISOLATED VALIDATION`: rdkafka honours the explicit partition on a real broker for idempotent producer; murmur2 placement vs a real aiokafka 0.12.0 run over a multi-partition topic; behaviour after partition-count change.

---

### 3. REDIS

- `bliss-redis` capabilities (`crates/bliss-redis/src/lib.rs`): single `redis::Client` + one multiplexed connection (lazy, re-established); `redis://`/`rediss://` (rustls+ring, system roots, optional CA PEM/insecure via `open_with_tls` `:97-117`, written without compiler); GET/MGET/SCAN/PING/ZADD(+EXPIRE Lua)/ZRANGEBYSCORE/ZREM/ZCARD/ZSCORE/SET EX/DEL; Lua scripts (rate-limit INCR+EXPIRE `:370-390`, outbox append, presence add/remove); pipelines; **pub/sub** subscribe (`:780-809`); a `*_clustered` variant of one presence op (`:648`) that only changes key tagging. **No `ClusterClient`, no `cluster-async` feature, no sentinel.**
- Which services need Cluster: legacy Go only when `REDIS_URL` holds several comma-separated URLs: `messaging-svc/internal/middleware/ratelimit_shared.go:122-148`, `messaging-svc/internal/readcache/readcache.go:155-185`, `ws-gateway/internal/store/store.go:85-115` (ws-gateway also `REDIS_CLUSTER_URLS`). Python services use a single URL. `docker-compose.prod.yml` (production checkout, names only): one `redis:7.4-alpine` service (`:606`), `REDIS_URL` pointing at `rediss://…@redis:6379/0` (`:611`), `REDIS_ADDR: redis://redis:6379` (`:1457`); **no cluster in production** -> latent.
- Rust behaviour on a multi-URL config: `ws-gateway/src/bin/ws-gateway.rs:1241-1250` and `ws-gateway/src/delivery.rs:55-67` refuse to start (clear message); `delivery-svc.rs:98` / `outbox-redrive.rs:100` hardcode `redis_clustered = false`; **`messaging-svc/src/app.rs:86` silently takes the first URL** for the read cache (and its rate limiter is in-process, not the Go shared Redis store — separate auditor). Authz MGET of `authz:v:{uid}` + `authz:ready` + `orgsusp:{org}` in one call would raise CROSSSLOT under a cluster (Go twin presumably same; NOT VERIFIED).
- `rediss://` against a real TLS Redis: not run (`MIGRATION_STATUS.md` redis row). Production compose already specifies `rediss://` -> first real TLS use will be in prod unless validated.
- Pub/sub users: authz/org-suspension announcements (`authz:changed`, `orgsusp:changed`); `Subscription` has no reconnect; consumers must re-check on drop (documented in source).

---

### 6. OpenTelemetry coverage
- `grep -i opentelemetry|tracing-opentelemetry|otlp` over all `Cargo.toml` and `Cargo.lock`: **0 hits**; registry cache has no opentelemetry crate. `REQUESTS.md` of sticky/integrations/telemetry list "NEW-CRATES-NEEDED".
- Legacy: Python `services/shared/tracing/tracing.py` (OTLP when `OTEL_EXPORTER_OTLP_ENDPOINT` set; PRODUCER spans + `traceparent` Kafka headers in outbox pollers, e.g. `task-svc/app/outbox.py:202-213`), Go `messaging-svc|notification-svc|ws-gateway/internal/tracing` + `messaging-svc/internal/store/dbtracing.go`.
- Rust: `sticky-svc/src/trace.rs`, `integrations-svc/src/trace.rs` (identical), `telemetry-svc/src/trace.rs` mint a syntactically valid `traceparent` when the env var is set (`integrations-svc/src/workers.rs:96-110` -> `publish_with_headers`) but cannot export spans: header refers to a never-exported trace. `bliss-kafka` consumer exposes `w3c_traceparent()` (`consumer.rs:32`) but no service continues a trace. `email-worker/src/runtime.rs:14` states OTel not ported. auth-svc, task-svc, billing-svc, messaging-svc, notification-svc, ws-gateway, sticky-relay, doc-converter: no trace propagation or env handling at all (task/billing/auth outbox rows publish **without** `traceparent` even if OTLP is enabled, unlike their Python legacy). Impact: loss of distributed tracing and trace-linked Kafka headers; env var silently ignored. Owner decision needed (not made here).

---

### 7. Docs-vs-source contradictions (cross-cutting)
1. `UNVALIDATED_SOURCE_CHANGES.md` "static lock check … 0 problems" vs lock with 27 duplicates, 58 dangling refs, 3 requirement violations (4.3). The doc's description of the lock edits (+5 members only) omits the 25 rewritten entries.
2. `README.md`/`MIGRATION_STATUS.md`/`ENVIRONMENT_GATE_REPORT.md`: "no Rust/cargo on the host" vs `~/.rustup/toolchains/1.100.0*` + `~/.cargo/bin` + `~/.cache/bliss-cargo` (4.1).
3. `README.md` "unwrap/expect/panic are denied outside tests" vs `Cargo.toml:94-96` `warn` (effective only through `-D warnings`) and `ws-gateway/src/frames.rs:138`.
4. `MIGRATION_STATUS.md` phase table: `bliss-kafka` partition parity "real kafka-go Hash over 33,852 placements" fine for Hash, but the same row/doc says the evidence predates the client replacement; sticky-relay remains labelled `PARITY_VALIDATED` (row 2, `MIGRATION_STATUS.md:42`) although its own `:119` says the status must not stand until rerun.
5. `MIGRATION_STATUS.md` `bliss-outbox`: "FOUNDATION IN PROGRESS … requires a real database suite before use by a service" while 5 services use it and `bliss-outbox-worker/src/lib.rs:6-8` mentions only two copies of the loop (there are five).
6. `deny.toml:13`, `.cargo/audit.toml:9`, `tools/dev/audit.sh:17-22` describe an rskafka-based build graph (ADR-06 replaced it with rdkafka); `MIGRATION_STATUS.md:86` admits deny not rerun.
7. `docs/migration/rust/*` sqlx "`json` feature" compile-risk is moot (4.x / 1.4): `sqlx-postgres` forces `sqlx-core/json`.
8. `crates/bliss-http-metrics/src/size.rs` header says it is appended by `crate::render`; `lib.rs:17` says "NOT ported"; file is not compiled.
9. `docker/toolchain.Dockerfile` comment "SASL_SSL, the transport kafkaauth configures" vs `security.rs:148` unsupported property (2.F-K2).
10. `CI` header "Every step is a command that was run locally" — true only for the 11-17/18 command set; `checks` now covers 29 members never built together.

---

### 8. Findings list (cross-cutting)

| ID | Sev | Cat | Title | Location | Detail / consequence | Evidence |
|---|---|---|---|---|---|---|
| F-X-01 | Critical | build | Corrupt Cargo.lock | `Cargo.lock:292-303,1129-1165,1844-1859,2306-2331,3342-3360` (+58 dangling refs, e.g. `:185,852`) | duplicates, stale references, 3 requirement violations; all `--locked` builds fail until regenerated | read source + script |
| F-X-02 | High | functional | Unknown librdkafka property | `crates/bliss-kafka/src/security.rs:146-150` | CA-configured TLS/SASL_SSL clients cannot be created; never tested | read source + librdkafka conf table |
| F-X-03 | High | test | Kafka evidence predates rdkafka rewrite | `evidence/phase0/kafka-broker-tests.txt`, `evidence/sticky-relay/*` vs `producer.rs`, `Cargo.toml:29` | no valid broker evidence for current producer, explicit partitions, Murmur2, TLS | doc claim + source |
| F-X-04 | Medium | ops | Supply-chain gate stale/red | `tools/dev/audit.sh:17-22`, `deny.toml:13`, `.cargo/audit.toml:9` | CI `checks` fails; D-C1 open | read source |
| F-X-05 | Medium | build | Production `.expect` fails clippy gate | `ws-gateway/src/frames.rs:138`; lint `Cargo.toml:94-96` | CI red; README contradicts | read source |
| F-X-06 | Medium | parity | No Redis Cluster client | `bliss-redis`; `ws-gateway.rs:1244-1250`, `delivery.rs:55-67`, `messaging-svc/src/app.rs:86` | refusal / silent first-URL vs legacy `NewClusterClient` (`ratelimit_shared.go:133`, `readcache.go:167`, `store.go:101`) | read source |
| F-X-07 | Medium | test | CI wiring incomplete, never executed | `.github/workflows/rust-services.yml` | 10 services without image build; 8 services' DB/Redis/Kafka suites not in CI; auth/messaging have none | read source |
| F-X-08 | Medium | parity/dup | Outbox loop x5, constant drift | `bliss-outbox/src/lib.rs:11,307`; `outbox-worker/src/lib.rs:41`; `auth-svc/src/events.rs:47`; `integrations-svc/src/workers.rs:27` | 900_000 vs 1<<20; dead `Outbox` API dead-letters at 8 attempts | read source |
| F-X-09 | Medium | perf/ops | Blocking metadata fetch per publish | `bliss-kafka/src/producer.rs:114-141,207` | blocks tokio workers up to 10 s; per-row metadata RTT | read source |
| F-X-10 | Medium | security/ops | Local rate-limiter copies without hard cap | `task-svc/src/middleware.rs:80-93`, `sticky-svc/src/middleware.rs:37-50`, `integrations-svc/src/middleware.rs:37-50`; `ws-gateway/src/frames.rs:127` clears all buckets when full | memory growth within a window / limiter reset | read source |
| F-X-11 | Medium | ops | No OTel anywhere | all Cargo.toml / Cargo.lock; `sticky-svc/src/trace.rs:1-13` | no spans; headers point to nonexistent traces; Rust outbox rows lack `traceparent` | read source |
| F-X-12 | Low-Med | parity | Async offset commit | `bliss-kafka/src/consumer.rs` `commit_offset` | silent commit failure; no `max.poll.interval.ms` handling | read source |
| F-X-13 | Low-Med | ops | ws-gateway image: no HEALTHCHECK/EXPOSE/overlay | `ws-gateway/Dockerfile`; legacy `services/ws-gateway/Dockerfile:70` | deploy health gate blind | read source |
| F-X-14 | Low-Med | build | rustls dual provider (aws-lc + ring) init-order dependency | `bliss-redis/src/lib.rs:73`; `auth-svc/src/redisx.rs`; lock rustls->aws-lc-rs, ring | possible `CryptoProvider` panic if a rustls client is built before `Redis::open` | read source; NOT VERIFIED |
| F-X-15 | Low | parity | Null key becomes empty key | `bliss-kafka/src/producer.rs:17-20`; `notification-svc/src/consumer.rs:882`; `email-worker/src/dlq.rs:107` | partition/keys differ for key-less legacy records | read source |
| F-X-16 | Low | parity | Event payload bytes differ (compact vs json.dumps / PG text) | `outbox/src/lib.rs:122` | wire/oversize-size difference | read source |
| F-X-17 | Low | security | `tls-rustls-insecure` compiled into all services; JWKS body uncapped | `bliss-redis/Cargo.toml:11`; `bliss-auth/src/jwks.rs` | reachable via env / legacy-preserved | read source |
| F-X-18 | Low | build | Orphan source file | `crates/bliss-http-metrics/src/size.rs` | dead, uncompiled | script |
| F-X-19 | Info | build | `KafkaPublisher::new` defaults to Go Hash | `bliss-outbox-worker/src/lib.rs:74` | a Python-legacy service forgetting `.partitioner(Murmur2)` silently repartitions | read source |
| F-X-20 | Info | ops | Toolchain installed on prod host contrary to docs | `~/.rustup`, `~/.cache/bliss-cargo` | doc contradiction; relates to incident 2026-11-20 | filesystem |

### 9. Claim verification
| Claim | Verdict |
|---|---|
| 13 shared crates, 29 workspace members all present | VERIFIED-IN-SOURCE |
| Toolchain 1.100.0 exists / pinned consistently | VERIFIED (host rustc 1.100.0 (0ef1bc386 2026-11-09); Dockerfile/CI/toolchain file agree) |
| Lock "static check 0 problems" | CONTRADICTED (4.3) |
| Cargo.lock 401 pkgs, +5 members only | CONTRADICTED (25 undocumented rewrites, 27 duplicates) |
| Partitioner Hash == kafka-go v0.4.48 | VERIFIED-IN-SOURCE + Go-oracle test (stale run, function unchanged) |
| Murmur2 == aiokafka default | VERIFIED-IN-SOURCE (independent re-implementation); no real-aiokafka evidence |
| Every Python-legacy Rust producer uses Murmur2, Go-legacy use Hash | VERIFIED-IN-SOURCE (section 2.3) |
| bliss-kafka "TLS 1.2 minimum like Go" | CONTRADICTED (invalid property) |
| CI covers all services | NOT-FOUND (4 jobs only; never run) |
| `bliss-outbox` safe to adopt | DOC-ONLY (docs say not; code adopted) |
| OpenTelemetry parity | NOT-FOUND |
| Redis Cluster parity | NOT-FOUND (refusal/first-URL) |

### 10. Audit limitations
No compiler/cargo/docker/network use; librdkafka property check and licence/feature checks used crate sources in the host's cargo registry cache (read-only); kafka-go and aiokafka sources are not on this host, so their behaviour is stated from the libraries' known code and the repo's Go oracle goldens. Test counts are grep counts (macros/generated tests not counted). Evidence-to-source binding is impossible because evidence carries no tree hash and all files share the copy mtime. Per-service security/parity details are out of scope here (other parts). Production compose was read only for REDIS/KAFKA env variable names (no `.env` or `keys/` files read).


---

## Merged record: SECURITY_AND_TENANT_ISOLATION_AUDIT

> **Former file:** `docs/migration/rust/analysis/SECURITY_AND_TENANT_ISOLATION_AUDIT.md` (last modified 2026-11-25, SHA-256 `d905421e15d04199…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Security and tenant-isolation findings across all entries, ranked, followed by each auditor's detailed security notes. Severity: Critical / High / Medium / Low / Info. "Preserved" = a legacy weakness reproduced for parity (not a regression, but a standing risk the owner should see).

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---
## Consolidated security findings (ranked)

All items are source-reading findings; none was exercised. IDs refer to the per-entry findings in `SERVICE_BY_SERVICE_FINDINGS.md` and the cross-cutting list in `CROSS_SERVICE_ARCHITECTURE_AUDIT.md`.

| # | Sev | Entry/entries | Finding | Location | Nature |
|---|---|---|---|---|---|
| S-01 | High | all Kafka users | `ssl.minimum.tls.version` is not a librdkafka 2.12.1 property (absent from the bundled `CONFIGURATION.md`, re-checked by lead) → any client with `KAFKA_SSL_CA_LOCATION` cannot be created; operators may be pushed toward plaintext | `rust-services/crates/bliss-kafka/src/security.rs:146-150` | regression/availability |
| S-02 | High | 7 messaging | Uploads/downloads fully buffered (≈2× `MEDIA_MAX_BYTES` per upload) vs 384 MB container ⇒ any authenticated member can OOM the pod | F-MSG-03 | DoS |
| S-03 | High | 1 auth | CAPTCHA route absent while required by default for login (non-macOS/iOS) and all sign-ups: either login fails or operators set `CAPTCHA_ENABLED=false`, removing the bot/credential-stuffing control | `auth-svc/src/routes/mod.rs:31-133`, `config.rs:175` | control removal |
| S-04 | High | 2 billing | No RLS: isolation is application predicates only; `app.org_id`/`app.bypass_rls` are set but no policy reads them; `/internal/*` token is service-wide with org from URL; no rate limiting (D-01 open; Python equivalent preserved) | `billing-svc/src/store/mod.rs:3-24`, `routes/internal.rs:5-9` | preserved weakness |
| S-05 | High | 1,2,4,7,8,14 | Ported **purge and ops jobs are not wired**: scripts/healthchecks still call `python -m app.jobs.*`; Rust images have no Python. GDPR `purge-orgs` could silently stop running after an image swap | `scripts/purge-orgs.sh:50`, `docker-compose.prod.yml` healthchecks | operational/compliance |
| S-06 | Medium | 7 messaging | Fleet-wide `rl:*` limiter not ported; 2 prod replicas ⇒ 2× allowance; limiter cache uses first URL only | F-MSG-05, F-X-06 | regression |
| S-07 | Medium | 7 messaging | JWT verification library differs from Go (kid-less tokens, algorithm set, `exp:0`, `iat`/`sub` requirement, truthy `aud` rejection); equivalence unproven (BW2-03) | `messaging-svc` verifier on `bliss-auth/src/jwt.rs:134-178` | unproven equivalence |
| S-08 | Medium | 7 messaging | 70+ call sites use blanket `begin_bypass()` (system scope); Go's one-transaction `app.bypass_rls` widening replaced by two transactions with explicit org/creator checks (non-snapshot) | `messaging-svc/src/store/mod.rs:122-127`, F-MSG-09 | isolation deviation |
| S-09 | Medium | 1 auth | Unbounded Argon2 concurrency (64 MiB each on `spawn_blocking`, no semaphore) vs 512 MB container | `auth-svc/src/password.rs:96-117` | DoS |
| S-10 | Medium | 14 ws-gateway, 8 notification | No HTTP header/read timeouts (slowloris) and no panic recoverer | F-ws-02/03, F-notif-03 | regression |
| S-11 | Medium | 13 telemetry, 12 task | Org-deletion purge leaves per-person data: telemetry omits `meeting_stints`, `activity_devices`, `activity_ingest_counters`; task never deletes `outbox` rows holding plaintext event bodies (both legacy gaps copied) | F-telem-01, F-task-08 | retention/GDPR (preserved) |
| S-12 | Medium | 8 notification | Cross-org recipient visibility and global `device_tokens` reassignment across users/orgs kept (D-02b) | `notification-svc/src/repo.rs` LIST_SQL, `access.rs:1-14` | preserved |
| S-13 | Medium | 4 email-worker | DLQ is a deny-list stripping 5 fields: invitee email and unredacted error text reach Kafka; non-UUID `eventId` wedges a partition; swallowed DLQ failure advances offset | `email-worker/src/dlq.rs:75-82`, `pg_store.rs:84-96`, `worker.rs:214-217,538-545` | preserved |
| S-14 | Medium | 15,16 | delivery-svc/outbox-redrive ignore `REDIS_CA_CERT`/`REDIS_TLS_SKIP_VERIFY` (Go applies them); production `REDIS_URL` scheme unknown (`.env.prod` not read; compose comment says bundled Redis is plain + requirepass) | `ws-gateway/src/bin/delivery-svc.rs:104`, `outbox-redrive.rs:109` | parity |
| S-15 | Medium | all (Rust runner) | Rust migration runner does not set `app.bypass_rls` before migration DML on FORCE-RLS tables; 3 auth migrations (0018, 0029, 0031) affected on restore-then-migrate | `bliss-db/src/migrate.rs:131-160`; legacy `auth-svc/app/db.py:~150` | silent partial backfill |
| S-16 | Medium | 14 ws-gateway | Cannot shut down on SIGTERM (`ctrl_c` only); `docker stop` ⇒ SIGKILL, abrupt WebSocket drops | `ws-gateway/src/bin/ws-gateway.rs:1580-1585` (lead re-checked) | availability |
| S-17 | Low | shared | `tls-rustls-insecure` compiled into every Redis client; JWKS fetch body not size-capped; dual rustls provider (aws-lc + ring) init-order risk | `bliss-redis/Cargo.toml:11`, `bliss-auth/src/jwks.rs` | hardening |
| S-18 | Low | shared | Local in-process rate-limiter copies with no hard bucket cap (task, sticky, integrations); ws-gateway clears all buckets when full | F-X-10 | memory growth/limit reset |
| S-19 | Low | 14 ws-gateway | `/presence/query` lets any authenticated user probe online status of any user id in any org; token accepted in query string (logged by proxies) — both Go behaviours | `bin/ws-gateway.rs:1179-1180,1102-1109` | preserved |
| S-20 | Low/Info | 1 auth | Legacy weaknesses kept: CSRF origin guard permits absent/`null`/localhost; super-admin login has no MFA and 5/min per-IP limit; unauthenticated `/metrics`; hard-coded support recipient; super-admin tokens non-revocable (no `av`/`sid`); `/internal/*` shared secret | F-auth-12 | preserved |
| S-21 | Low | 2 billing | Webhook has no event-id replay record (idempotent only by purchase/donation state); HMAC itself verified sound | `billing-svc/src/routes/webhook.rs:107-231` | preserved |
| S-22 | Info | 1,2,4,6,… | **Rust hardening vs legacy**: refusal to run on superuser/BYPASSRLS roles outside development; startup FORCE-RLS verification on 6–14 tables; Microsoft chat-id `..` rejection; OAuth callback state looked up in a system scope then tenant scope | `bliss-db/src/pool.rs:85-95`, service `main.rs` | improvement (but see billing staging breakage) |

### Question-by-question coverage

* **JWT verification / issuer / audience / expiry / JWKS rotation:** `bliss-auth` is EdDSA-only, requires `exp`,`iat`,`sub`, issuer-checked, leeway 30 s, and **rejects any truthy `aud`** (PyJWT without `audience` does the same, so Python services are equivalent; Go services accepted `aud`-less/`iat`-less tokens, so Go-replacing services are *stricter* — F-notif-06). JWKS: current + previous kid; breaker→503 `auth keys unavailable`. The `aud` policy question (JWT `aud` decision) is open.
* **Service-to-service auth:** constant-time `X-Internal-Token` compare (`bliss-internal-auth`), per-callee in billing, shared secret in auth/messaging; ws-gateway ↔ delivery-svc uses signed peer push (`peer.rs`, no unsigned fallback; refuses to advertise without a signing key).
* **Authorization consistency across surfaces:** authz guard (`bliss-authz`) is wired for HTTP; Kafka consumers/background jobs operate in explicit system scopes (`SystemPurpose`/`CrossOrgWorker`) — messaging/notification/email use blanket system scope for consumers as Go did. WebSocket auth in ws-gateway follows Go (token in query, claims verification, frame admission, `authz:changed` watcher over Redis pub/sub rather than Kafka).
* **Tenant isolation:** RLS-based for auth/task/sticky/telemetry/integrations/messaging via `bliss-db`; **none** for billing (D-01), email-worker (D-02a), notification (D-02b). Redis tenant keys: `authz:*` per-user, `mc:up:{org}:{user}`, `presence:u:<id>` (user-scoped, no org component — cross-org oracle S-19).
* **Encryption:** `bliss-crypto` (AES-GCM envelope, `Dev` and `VaultTransit` KEK providers; interop with Python/Go tested 2026-11-17/18 for the pre-edit crate) — integrations/task refuse `kms`; auth/messaging wire Vault Transit.
* **SSRF:** messaging — no unfurl/link-preview feature, fixed HTTPS provider hosts for maps/geocode; integrations — provider endpoints hard-coded; doc-converter — see its security notes below.
* **Webhook signatures / replay:** Razorpay HMAC (billing) verified; LiveKit webhook (messaging) ported; AEIV webhook (auth) **not line-read** by the auditor; replay protection is state-based only.
* **Audit logging:** auth `audit_append()` is the only write path (advisory lock `audit:<org>`, same hash recipe); admin audit chain direct INSERT is legacy behaviour; D-04 (audit-role provisioning) cannot be determined from source.
* **Secrets handling:** no secret-reading was performed by this audit; auth strips 7 secret event types from outbox payloads (pulled via `/internal/outbox-events/{id}`); messaging `authdiag` temporary logs never log the token.


## Per-entry security notes

### Entry 1 — auth-svc

#### Security & tenant-isolation notes
- JWT verify (`security.rs:52-105`): bearer header -> unverified header -> truthy `kid` required (`missing kid`) -> JWKS key (503 `auth keys unavailable` on breaker/fetch error, `unknown signing key` on miss) -> `bliss_auth::jwt::decode` (EdDSA only, issuer = `JWT_ISSUER`, leeway 30 s, requires `exp`,`iat`,`sub`; `bliss-auth/jwt.rs:134-178`) -> `sub`/`org_id` truthy (`incomplete claims`) -> `AuthzGuard.check` (`allow_admins=true`, `RearmOnReject`, `main.rs:60-62`). Order and strings match `security/auth_dep.py:93-143`. `aud`: legacy `jwt.decode` passes no `audience`, so PyJWT rejects any token with a truthy `aud`; Rust refuses any truthy `aud` (`bliss-auth/jwt.rs:177-179`) and never mints one (`keys.rs` claim list). MATCH.
- Duplicate bearer verification: legacy design verifies once in `PrincipalMiddleware` and caches (`middleware.py:157-184`); the Rust middleware does the same (`middleware.rs:200-215`, `CachedPrincipal`) and extractors reuse it (`security.rs:107-120`). Residual duplicates, identical to legacy: (a) a token that FAILS verification is verified a second time by the extractor (middleware swallows, `resolve` re-runs) -> double JWKS lookup / double guard Redis call / double `authz_rejected` log, (b) MFA enrollment calls `verify_bearer` again after the middleware (`routes/mfa.rs:74` = `routes/mfa_service.py:110`). No duplicate on the success path for ordinary routes. The migration doc's "double bearer verification removed" claim (matrix, other service) does not apply here.
- auth-svc verifies its own tokens by HTTP-fetching its own `JWKS_URL` (`config.rs:130`, `main.rs:70`) although it holds the key locally; same as legacy; startup ordering risk only on a cold cluster (3 s timeout + breaker).
- Tenant isolation: all org-scoped handlers open `dbx::begin_org*` (`app.org_id` GUC); pre-context flows use `begin_bypass` (`AuthPreContext`) exactly where legacy used `set_bypass_rls`; the Rust DB layer additionally refuses to start on a superuser/BYPASSRLS role outside development (`main.rs:108-109`, `bliss-db/pool.rs:85-95`) and checks FORCE RLS on 8 tables (`main.rs:120`). Legacy had only config-level checks. Improvement.
- Refresh reuse detection (`service.rs:478-556` vs `service.py:785-951`): same row lock, same 30 s grace + `is_latest_in_family` + one-time `rotated_to` write, family revocation committed before the 401, deactivated/pending-deletion/subscription backstops. MATCH (read).
- Lockout/enumeration: dummy verify on unknown email; atomic counter; identity-level lockout; failed count persisted after rollback (`service.rs:771-805` = `service.py:1236-1301`). MATCH.
- Argon2 params: `password.rs:30-40` default t=3, m=65536 KiB, p=4, 32-byte tag, 16-byte salt = argon2-cffi 23.1.0 defaults (`requirements.txt:8`); env overrides >0; verify uses stored params. MATCH on paper; `dummy_verify` hash falls back to empty string if hashing ever failed (`password.rs:129-131`), making misses cheap (Low).
- TOTP: SHA-1, 30 s, 6 digits, +/-1 window, largest-matching-counter + `FOR UPDATE` replay counter (`totp.rs`, `mfa.rs:305-318` = `mfa_service.py:179-215`); RFC 6238 vectors in unit tests (never run).
- Internal routes: constant-time compare, fail closed on empty secret, token checked before body validation (`routes/internal.rs:30-37`).
- Audit: all audit writes go through `audit_append()` with the same advisory lock key `audit:<org>` and hash recipe (`audit.rs:61-115` = `service.py:1542-1611`); `isoformat` rendered by PostgreSQL to match Python's `isoformat()` (`dbx.rs:155`). No direct `INSERT INTO audit_log` in Rust (`grep` clean). Platform admin chain `admin_audit_log` direct INSERT is legacy behaviour (`admin/audit.py:102`).
- Secrets in events: 7 secret event types stripped of 5 fields + `outboxId`, pulled via `/internal/outbox-events` (`events.rs:111-133`, `internal.rs:96-115`) = legacy.


### Entry 2 — billing-svc

#### Security & tenant isolation notes
* Authn: bearer JWT through `bliss_auth::Authenticator` (EdDSA only, issuer checked, `sub/exp/iat` required, 30 s leeway, any truthy `aud` rejected: `crates/bliss-auth/src/jwt.rs:134-178,205`) + stale-authorization guard with `RearmOnReject`. Equivalent to PyJWT call at `auth.py:75-84`. Rust requires `org_id` claim to be a UUID (`org_scope`, `store/mod.rs`): a non-UUID `org_id` is a 500 on every JWT route (also an unhandled driver error in legacy). `org_admin` = JWT role; `platform_operator` = row in `platform_operators` (`auth.rs:50-59` vs `platform_authz.py:15-34`).
* Webhook: HMAC-SHA256 over the raw body, hex, constant-time compare, fail-closed when the secret or signature is empty (`razorpay.rs:225-234`; legacy `razorpay.py` webhook verify). Org is never read from the payload; settlement uses the stored purchase row.
* Internal routes: `X-Internal-Token` via `bliss_internal_auth::matches` (constant time, fail-closed on empty expected/provided: `crates/bliss-internal-auth/src/lib.rs:25-35`); order of checks (body decode -> 401) reproduced (`routes/internal.rs:35-60`).
* Tenant isolation in effect: purchases/donations/ledger/memberships are filtered by `org_id` (and `user_id` for donations) on the first lookup, then by id (legacy). IDOR check: `GET /purchases/{id}` -> `fetch_for_org(id, org)` (`store/purchases.rs:91`), `retry/confirm` -> `fetch_for_org` then lock-by-id, donation get/confirm -> `id AND user_id AND org_id` (`store/donations.rs:97`). No regression found; no hardening added.
* Secrets: `razorpay_key_secret/webhook_secret/internal_token` are plain `String` in `Settings` (Debug derive on Settings not checked for redaction: NOT VERIFIED).
* Non-superuser role requirement is new and only meaningful once policies exist (F-01/F-02).


### Entry 3 — Entry #3 doc-converter (Python, stdlib http.server)

#### Security notes (doc-converter)
- Zip: central-directory-only inspection, same limits as legacy (entries 20000, total uncompressed 1 GiB, ratio 200 above 1 MiB, encrypted flag): src/validate.rs:`check_entries` vs app/validate.py:`check_zip`. Ratio compare is integer (`size > ratio*packed` in u128) versus Python float division; same result except float rounding at extreme sizes.
- Magic check precedes everything (`check_magic`); short files simply fail to match.
- Path traversal: the input path is `<jobs_root>/<uuid32>/in/in.<kind>` where `kind` is chosen from the static spec table (src/spec.rs); no client-supplied filename or path component is used. SSRF: no network code (the converter runs on an internal-only network; evidence security-check.txt shows 18/18 incl. no internet/DNS).
- Sandbox: `env_clear` + only PATH/HOME/LANG, own process group killed on timeout and again after exit, prlimit cpu/nofile/fsize, 0700 job dirs, workspace removed (awaited) before the response is written, graceful drain <= 8 s (src/convert.rs:`run_soffice`, `JobDir`; src/server.rs). Match with legacy.
- Limits: `CONVERT_*` env names/defaults identical (src/config.rs vs app/config.py). RLIMIT_AS/NPROC off by default, as legacy.


### Entry 4 — email-worker

#### Security & tenant isolation notes
* D-02a: `email_consumed` / `mail_transport` have no `org_id`; every statement is a global coordination-key query run under `begin_system(CrossOrgWorker)` (sets `app.bypass_rls`, read by nothing) (`pg_store.rs:1-17`). Same as legacy.
* The tenant barrier for relayed mail is an application cross-check: event `orgId` must equal the recipient's `orgId` fetched from auth-svc (`relay.rs:442-449`; legacy `relay_consumer.py:1272-1281`); for `mail.outbound` the sender's org must equal the event org (`relay.rs:487` vs `:1318`). Preserved.
* Secrets: single-use URLs never travel on Kafka; fetched from auth-svc by `outboxId` (`worker.rs:246-262`), stripped from the DLQ envelope (`dlq.rs:30,75-82`); relay DLQ is an allow-list with envelope hashed (`dlq.rs:34-72`). Header injection: `safe_header`/`safe_filename` ported (`logsafe.rs`, `mail.rs` header sanitising). Attachment budget and fetch go through messaging-svc with the internal token (`clients.rs`). No SSRF surface found (bases come from env).
* Presence gate fails open on Redis error (skip mail; same as legacy).
* Timeouts: Redis 2 s (redis-py had none, `presence.rs:42-46`); auth/messaging/integrations clients carry the internal tokens in headers only.


### Entry 6 — Entry #6 integrations-svc (Python/FastAPI)

#### Security & tenant isolation notes
- Token encryption: bliss-crypto Cryptor (per-org DEK, AES-GCM envelope, blind index) with Python interop evidence (evidence/phase0/crypto-interop.txt, 2026-11-17T10:27Z: Rust consumes Python output, Python verifies 1,746 Rust items, 0 mismatches). All bliss-crypto src files match the freeze. Dev KEK only for this service (F-IS-01). `org_keys` purged last; DEK cache purged on org.deleted (workers.rs:`purge_org`).
- OAuth: state is `secrets.token_urlsafe(32)` equivalent (`oauth::random_token(32)`), PKCE verifier/challenge, 10-minute expiry, single-use, browser-session cookie (HttpOnly, SameSite=lax, Path=/ext, Max-Age=600, Secure when redirect_uri is https; app.rs:799-808), cookie name derived from state, provider must match state row, snapshot of client id/secret encrypted at start, reconnect by a teammate refused (ON CONFLICT ... WHERE owner_user_id = EXCLUDED.owner_user_id). Return target is a mode (`desktop` or fixed `/app/integrations`), never a client URL (finish.rs `DESKTOP_RETURN`, unit test `a_client_supplied_return_value_can_never_become_a_redirect_target`). Matches legacy.
- Enterprise plan gate and `org_admin` gate for token-paste providers preserved (app.rs:553-575).
- Webhook signature validation: legacy has NO webhook receiver (main.py mounts only router, internal_router, oauth_router; no hmac/signature code under app/; `receives_webhooks=False`, providers/base.py:42,61); Rust has none either; every `/ext/*/webhook*` path 404. Nothing to compare; `webhook_token` is still generated for slack token-paste connections (app.rs:695), as legacy.
- SSRF: provider base URLs are compile-time constants (provider/http.rs `Endpoints::default()`, only tests substitute); redirects disabled (`Policy::none()`), 10 s/15 s phase timeouts, user-supplied values only appear percent-encoded in URL paths (`quote`) or JSON bodies. Same as legacy httpx (follow_redirects off by default). No user-supplied URL is ever fetched.
- Internal send: validation precedes token check (FastAPI order), 1 MiB cap, idempotency claim table `message_send_attempts`, ambiguous outcome stays `sending` -> 409.
- Rate limit: 600/min per user/IP, fail-open on Redis errors (middleware.rs:34-40), key `integrations-svc:ratelimit:<bucket>:<window>` (D-06 open).
- No `.env` files read; no secrets logged in the code paths read.


### Entry 7 — messaging-svc

#### Security & tenant isolation notes

- Auth: JWT verification and authz-version guard (`R/src/auth.rs`, `app.rs:92-100`): see F-MSG-06. Every `/api/v1` route is behind per-IP limiter -> verifier -> per-user limiter (`app.rs:228-232`); unauthenticated surfaces are `/healthz`, `/readyz`, `/metrics`, `/internal/*` (token in handler), signed `/media/*`, `/livekit/webhook` - same set as Go. `/metrics` is unauthenticated in both.
- Internal routes: all 13 present; constant-time, fail-closed token (`http.rs:19-26`, `bliss-internal-auth/src/lib.rs`). Body is read (<=1 MiB) before the token is checked in some handlers (same shape as Go: cap applies first).
- Signed media: HMAC link verified before parse, `kind` must be attachment, org-suspension re-checked via the shared guard (`media_api.rs:288`), scope membership re-checked as the granted user on every hit; MATCH Go. Recording grants (`kind=r`) are refused by `download_media` (no recording route exists).
- LiveKit webhook (`livekit.rs:225-290`): HS256 only, `iss` = API key, 120 s skew on exp/nbf/iat, body-SHA-256 claim compared constant-time against any of the four base64 spellings, 401 `forbidden` when LiveKit unconfigured (Go: same, `recordings.go:183-201`). No replay protection (no `jti` store) in either; webhook handlers are idempotent state moves. Differences: Rust does not require `exp`/`nbf` presence (`number("exp").is_some_and`), jwx may; low impact since the body hash binds the payload.
- Tenant isolation: tables protected by RLS; startup `require_forced_rls` for 14 tables; request paths use `begin_org`/`begin_caller`; system-scope paths enumerated in F-MSG-09. Org purge `org.deleted`: table list verified identical to legacy (below).
- DEK handling: dev KEK defaults refused in production (`config.rs`), superuser role `taskboard` refused (`config.rs`), `bliss-db` `PrivilegedRolePolicy::Refuse` in non-development (`main.rs:79-83`) - whether the production role `messaging_user` has `BYPASSRLS` (error text in config says "bypasses Row-Level Security") is NOT VERIFIED; if it does, Rust refuses to boot (`crates/bliss-db/src/pool.rs:86-89`). Owner question Q-BILLING-ROLE covers this class.
- Rate limiting: F-MSG-05. Uploads: per-org daily cap check is not atomic (also legacy). Memory DoS: F-MSG-03.


### Entry 8 — notification-svc

#### Security & tenant isolation notes
* Authn via `bliss-auth` + authz guard with `allow_admins` so owners/admins of a SUSPENDED org still read billing notices (`main.rs:140-146` vs `main.go:~86`). `api_auth_layer` returns Go's plain `{"error":...}` bodies and maps only the three guard codes through; all token failures are `invalid token` (`api.rs:343-377`).
* Identity is taken from verified claims only; device registration never reads user/org from the body (`api.rs` register_device; Go `devices.go:25-28`). Unregister is scoped to `user_id` (`repo.rs:375`).
* FCM: key never leaves process; token value never logged (`push.rs` dispatcher comments; Go same). SSRF: FCM base fixed; `token_uri` comes from the service-account JSON (operator-controlled).
* Body limits: device bodies 8 KiB (`api.rs:70`). No rate limiter (none in legacy; none added).
* DB role: `Db::connect` Refuse outside development (`main.rs:85-92`), legacy had no check; live `notification_user` attributes NOT VERIFIED.


### Entry 10 — Entry #10 sticky-relay (Go to Rust)

#### Security & tenant isolation notes
- Internal token header to sticky-svc, no redirect following (deliberate hardening, documented). No DB, no tenant data stored. Kafka SASL/TLS parsing verified against the legacy binary for 179 environments (11-18; crates/bliss-kafka/src/security.rs unchanged since freeze).


### Entry 11 — Entry #11 sticky-svc (Python/FastAPI)

#### Security & tenant isolation notes
- JWT verification (shared bliss-auth): EdDSA, kid handling, iss, exp/iat required, 30 s leeway, JWKS breaker, authz guard (Redis). Legacy requires no `aud`; Rust adds none. JWT `aud` decision is open workspace-wide.
- User routes use `Tenant::new(org)` transactions; workers use explicit `CrossOrgWorker`; request input never selects system scope. Internal route compares `X-Internal-Token` with `bliss_internal_auth::matches` (constant time; unset expected token fails closed); 403 `invalid internal token` after query validation, as legacy.
- Docs routes absent in production (`state.production`, app.rs:96), matching legacy `docs_url=None`.


### Entry 12 — task-svc

#### Security & tenant isolation notes
* **Auth.** `bliss-auth` verifies EdDSA only, issuer (not audience — same as legacy `auth.py:~115` which also passes no `audience=`), `exp/iat/sub` required, 30 s leeway, unknown/absent `kid` rules as legacy (`bliss-auth/src/authenticate.rs:95-136`), then the authz-version guard with the request method (`:148-151`). Legacy preserved (no `aud`).
* **Single verification claim (CachedAuth) — VERIFIED-IN-SOURCE, not run.** `middleware.rs:114-129`: the principal middleware verifies once (only when an `Authorization` header is present; `verify_bearer` returns early for no/non-bearer header, `authenticate.rs:95-102`) and scopes the result in a task-local `VERIFIED` tuple `(header, method, result)`. `app.rs:53-69`: `CachedAuth::verify_bearer` returns the cached result when header AND method equal, else re-verifies. I enumerated every `verify_bearer(` call (about 45 handler sites): all go through `state.auth` (`Arc<CachedAuth>`, `app.rs:84`), and each passes the HTTP verb that matches its route (GET reads/analytics/export/comments-GET/schedules-GET, POST creates/transitions/review/reassign/comments-POST/hide, DELETE unhide/withdraw/cancel schedule, PATCH schedule update). Therefore one guard check per authenticated request. Also fixes the legacy double check on a FAILED token (legacy re-verified in `require_principal`; Rust reuses the cached failure). Internal routes (`internal.rs`) never call `verify_bearer`. Caveats: relies on `tokio::task_local!` crossing `Next::run` (same task, no `tokio::spawn` in handlers on this path); NOT VERIFIED — REQUIRES ISOLATED VALIDATION; no test asserts `authz_check_total` increments once.
* **Tenant isolation.** Every handler opens `Db::begin(Tenant::new(org))` with the verified `org_id`; cross-org work (consumer, sweeper, schedule worker, purge, prune, readyz) uses `begin_system(CrossOrgWorker)`. Analytics visibility rules re-read: task analytics = sender or assignee else 404 (`analytics.rs:431-470`), channel analytics = messaging-svc membership check (`:553-563`), project analytics = `authorized_project` predicate else 404 (`:592-625`), overview non-admin row filter + workload restricted to `ta.assignee_id = me` (`:758-762`); matches the legacy docstrings (`tasks_analytics.py:82-130,188-215,303-330,554-600`).
* **Internal token auth** constant-time, fail closed on empty secret (`internal.rs:39`, legacy `shared/internal_auth`).
* **Rate limiting** present (see F-task-04) with the legacy trust model for `X-Forwarded-For` (skip `TRUSTED_PROXY_HOPS` from the right, `middleware.rs:236-253`; unit test pins it). Redis `INCR`+`EXPIRE` is one Lua script (`bliss-redis/src/lib.rs:373-393`), 250 ms timeouts, fails open.
* **Secrets/logging**: prod validators for DATA_* sentinels, DB URL `sslmode=verify-full`, dev KEK only (`config.rs:70-145`). I did not read `.env*`.
* Legacy weaknesses preserved: no `aud` check; outbox plaintext retention (F-task-08); `X-Internal-Token` routes sit behind the public rate limiter keyed by caller IP (telemetry-svc's own address is shared).


### Entry 13 — telemetry-svc

#### Security & tenant isolation notes
* **Auth**: same `bliss-auth` flow as task-svc (EdDSA, issuer, no `aud`, authz guard with method). The principal middleware pre-verifies and `authenticate()` reuses it (`http_layer.rs:55-62`, `api.rs:344-367`); on a failed pre-verification the handler verifies again (identical to legacy `require_principal`).
* **RLS posture**: all 15 org-bearing tables in the startup check are FORCE RLS in legacy SQL (F-telem-09); background paths (consumer, sweeper, roller, purge, prune, readyz) use `begin_system(CrossOrgWorker)`; request paths use `Tenant`. `consumed_events` and `meeting_sync_state` have no RLS in legacy (by design; the first has no `org_id`). The evidence line "telemetry-svc: 14 migrations applied, 47 RLS policies, all forced" (migration runner against the real SQL) supports that.
* **Fabrication resistance** (client claims bounded, device cap, `source` stored): ported with the legacy constants; not diffed here. Beacon `source` accepts only `web|desktop` (`beacon.rs:620-621` = `schemas.py:91`); org/user always from the token.
* **Data retention/security gaps**: F-telem-01 (purge omissions), `activity_sessions.app_name/domain` plaintext (legacy design, purge covers it), stale `ingest_tokens` hashes.
* **Rate limiting**: user-else-IP key, hop-skipping XFF (`ratelimit.rs` `ip_key`); fail open on store error (legacy).
* **Request-id on 429** correctly uses the inbound header (legacy fidelity; contrast F-task-05).
* **SQL composition**: legacy builds `AT TIME ZONE '{tz}'` with an f-string from config (`jobs/rollup.py:42`, `prune.py:130`) — config-sourced, not user input; Rust accepts only the UTC literal so the point is moot.


### Entry 14 — ws-gateway

#### Security & tenant-isolation notes
- `/internal/push` two-factor (shared token constant-time via `bliss_internal_auth::matches`, then body-bound signed JWT or explicit legacy opt-in) read and consistent with Go; role is derived from the verifying key, never a claim (`push.rs:~215-260`). Replay guard is per-process/per-node (same documented Go limit). Batch authorization by role (`authorize_batch`) not re-read.
- Hub delivery is by user id; there is no cross-user path except `/internal/push` (authenticated) and signalling (same-org presence gate). `broadcast()` filters on connection `org_id` (`gateway.rs:262`).
- Origin allowlist is exact; empty Origin -> 403 (browser-only gateway; non-browser clients without Origin cannot connect, same as Go).
- `unwrap`/`expect`/`panic!` in non-test code of the whole crate: one `expect("inserted above")` (`frames.rs:138`), safe by construction. No `unsafe`.
- JWT/JWKS/authz-guard correctness lives in `bliss-auth`/`bliss-authz` (other auditors). Note: `AuthzGuard::build(&authz_url, ..)` where `authz_url` = `AUTHZ_REDIS_URL` or `REDIS_URL` else **empty string** (`bin:1312-1317`) while the main client defaults to `redis://redis:6379/0` (`bin:1241-1243`) - if neither env var is set the guard is built with an empty URL (behaviour depends on `AuthzGuard::build`; Go `authzver.FromEnv` same env reading). NOT VERIFIED.


### Entry 15 — delivery-svc

#### Security notes
Push client signs over the exact bytes (`pushclient.rs:107-124`), fresh JWT per request; refuses to start without `WS_GATEWAY_PUSH_SIGNING_KEY` unless legacy flag (`bin/delivery-svc.rs:115-142`) == Go `main.go:94-103`. Internal token required non-empty. No secret logging seen (token/keys never in `tracing` fields). Reqwest uses rustls with native roots; no SSRF surface (addresses come from Redis `node:<id>` registry written by gateways - a compromised Redis writer could point pushes anywhere, same as Go; payload is signed + token-authenticated so the receiver is trusted by token). Legacy-auth fallback explicitly opt-in.


### Entry 16 — outbox-redrive

#### Security notes
Reads only the configured topic; writes only user-supplied recipient ids from parked records into `outbox:user:<id>` keys. A malicious/corrupt parked record can cause writes for arbitrary user ids (including other tenants) - same trust model as Go (topic is internal, ACL'd by Kafka). Payload bytes are opaque and capped by Kafka message size (<=900 KiB at park time, `park.rs:35`); replay hydrates/validates on the client side.


---

## Merged record: BUILD_AND_DEPENDENCY_READINESS

> **Former file:** `docs/migration/rust/analysis/BUILD_AND_DEPENDENCY_READINESS.md` (last modified 2026-11-25, SHA-256 `30fabfc5b78bc98d…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Static build-readiness assessment. **Nothing here claims the code compiles.** Every "OK" means a static cross-check passed; every consequence marked NOT VERIFIED requires an isolated cargo run.

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---
## Verdict

**Not build-ready.** Manifest-level hygiene is good; the lock file is not.

| Check | Result |
|---|---|
| Workspace members (29 = 4 tools + 13 crates + 12 services) | all exist, all have `Cargo.toml`; no unregistered crate dir |
| `mod x;` declarations vs files (381) | 0 missing; 1 orphan source `crates/bliss-http-metrics/src/size.rs` |
| `workspace = true` keys vs `[workspace.dependencies]` | 0 undefined; 0 unused |
| `use bliss_*` vs each Cargo.toml | 0 undeclared |
| Feature names / `[[bin]]` paths | resolve against cached registry sources |
| **`Cargo.lock` consistency** | **FAIL — 23 duplicate (name,version) pairs (27 duplicate entries), 15 distinct (58 total) dangling `dependencies` refs, 3 requirement violations (`base64`, `getrandom`, `nix`)**. Lead reproduced the duplicate/dangling counts independently. Frozen lock (`fde785e2…`) was clean |
| Lock checksums | 337/337 checked match cached `.crate` files; 8 not cached — checksums are real, structure is wrong |
| Toolchain pin | `1.100.0` (installed under `~/.rustup/toolchains/1.100.0-x86_64-unknown-linux-gnu`, rustc commit date 2026-11-09), edition 2024, `rust-version 1.100`; consistent across toolchain Dockerfile, CI, `clippy.toml`, `rustfmt.toml` |
| Native libs | rdkafka `cmake-build` + `ssl-vendored`: service Dockerfiles build in the pinned `rust:trixie` image (cmake/g++/perl present); runtime image installs `libsasl2-2` |
| email-worker `smtp-lettre = []` | with CI `clippy --all-features`, `lettre_transport.rs` imports an undeclared crate (E0432) |
| Clippy gate | production `.expect` at `ws-gateway/src/frames.rs:138` (workspace lint is `warn`, CI uses `-D warnings`) |
| `deny.toml` / `tools/dev/audit.sh` | stale: ignore reason says chrono is only via `rskafka` (not in lock); chrono's dependents are integrations-svc and telemetry-svc ⇒ `audit.sh` fails (D-C1) |
| Unknown librdkafka property | `bliss-kafka/src/security.rs:148` — runtime, not compile, failure |
| Docs vs host | docs say "no Rust on the host"; `~/.rustup`, `~/.cargo`, `~/.cache/bliss-cargo` (834 MB) exist on the production host — relevant to the 2026-11-20 disk-full incident |

Realism: after a dev-host `cargo generate-lockfile` + diff review, expect a long compile-fix loop: ~147k lines of Rust, large parts "written from memory of the API" (redis 1.8 `AsyncConnectionConfig`, lettre 0.11, ring RSA, `redis-rs` TLS options) per the project's own UNVALIDATED_SOURCE_CHANGES.md. Do not predict compilation outcome.

---


### 4. Build / dependency readiness (static)

#### 4.1 Toolchain
- `rust-toolchain.toml`: channel `1.100.0`, components rustfmt/clippy, profile minimal. **1.100.0 exists**: `~/.rustup/toolchains/1.100.0-x86_64-unknown-linux-gnu` (rustc `1.100.0 (0ef1bc386 2026-11-09)`, cargo 0.101.0, installed 2026-11-19 11:56) and `~/.cargo/bin` rustup shims, plus `~/.cache/bliss-cargo` (834 MB registry, crates incl. rdkafka 0.38/0.39, redis 1.8.2). **Doc contradiction**: `rust-services/README.md` ("Nothing is installed on the host"), `MIGRATION_STATUS.md` ("The host has no Rust"), `ENVIRONMENT_GATE_REPORT.md` ("rustc, cargo not installed") vs this install on `Blisswork-prod` (also relevant to the 2026-11-20 disk-full incident: 29-37 GB of `rust-services/target` on prod).
- `docker/toolchain.Dockerfile` pins `rust:trixie@sha256:0b0ea868…` (comment: rustc 1.100.0, 2026-11-09 — consistent with the installed rustc commit date); CI and all service Dockerfiles use the same digest; `tools/dev/cargo.sh` default image `bliss-rust-toolchain:1.100.0`. `workspace.package`: edition 2024, rust-version `1.100`, `clippy.toml msrv 1.100.0`, `rustfmt.toml` edition 2024. `resolver = "3"`. Consistent. `if let … && let …` chains used (needs edition 2024) fine.
- Toolchain Dockerfile installs `cargo-deny cargo-audit` with `--locked`; build jobs capped by `CARGO_BUILD_JOBS`.

#### 4.2 Workspace membership (script)
29 members = 4 tools + 13 crates + 12 services; **every member dir has a Cargo.toml; no unregistered Cargo.toml dir** exists under rust-services. `workspace.dependencies`: 0 unused; 0 `workspace = true` keys missing from `[workspace.dependencies]`; all `path` deps exist; all explicitly-requested features exist in the locked crate versions (checked against the registry cache sources, `feat.py`: no output); all `[features]` internals and `[[bin]]` paths resolve; every member inherits `[lints] workspace = true`. Style only: `uuid`, `bliss-db`, `bliss-crypto` re-declared locally with different features in 20+ crates (feature unification still works).
- `mod x;` vs files over all 381 declarations: **0 missing**; **1 orphan** source file: `crates/bliss-http-metrics/src/size.rs`.
- `use bliss_*::` / `response_diff::` crates: all declared in the using crate's Cargo.toml (0 undeclared; none dev-only used in src). Generic `crate::` name scan: only false positives (`ring::hmac`, `axum::http`).

#### 4.3 Cargo.lock (hand-edited; X-01)
`Cargo.lock` header `version = 4`, 401 `[[package]]`, **0 packages without checksum**, only `registry` + path sources. Compared with the frozen snapshot lock (sha `fde785e2…`, 396 pkgs, internally consistent: 0 dups, 0 dangling refs), the current lock (sha `aca12a66…`, mtime 2026-11-23 09:33, i.e. after the last documented edit):
1. +5 hand-written workspace entries (auth-svc, billing-svc, email-worker, messaging-svc, notification-svc) — documented.
2. **Undocumented**: 25 existing entries rewritten in place to newer versions/checksums while keeping their old `dependencies` references: base64 0.22.1->0.23.1, cpufeatures 0.2.17->0.3.1, foldhash 0.1.5->0.2.0, getrandom 0.2.17+0.3.4->0.4.3 (x2 entries), hashbrown 0.15.5->0.17.1, nix 0.30.1->0.32.0, r-efi 5.3.0->6.0.0, rand 0.8.8/0.9.5->0.10.4, rand_chacha 0.3.1->0.9.0, rand_core 0.6.4/0.9.5->0.10.1, redox_syscall 0.5.18->0.9.5, syn 2.0.119->3.0.10, thiserror 1.0.69->2.0.21 (+impl), windows-* 0.48/0.52->0.52.6/0.61.2, etc. (diff of name/version/checksum lists).
3. Resulting state (script `dup.py`/`chk.py`): **27 duplicate entries** (23 name+version pairs: e.g. `base64 0.23.1` at lines 292 and 298; `getrandom 0.4.3` at 1129/1143/1157; `rand 0.10.4` at 2306/2317/2328; `nix 0.32.0` at 1844/1856; `thiserror 2.0.21` at 3342/3351 …), **58 dangling dependency references** (e.g. 17x `"base64 0.22.1"`, `"getrandom 0.3.4"` at lines 185,368,411,448,904,1548,3188; `"nix 0.30.1"` line 852, `"syn 2.0.119"`, `"rand_core 0.6.4/0.9.5"`, `"thiserror 1.0.69"`), 25 packages unreachable from any member (old windows-targets etc.).
4. Requirement violations vs member Cargo.toml: `base64 "0.22"` (11 members: response-diff, golden-capture, bliss-crypto, bliss-auth, task, integrations, ws-gateway, telemetry, auth, email-worker, notification) locked 0.23.1; `getrandom "0.3"` (workspace + bliss-crypto, bliss-error, bliss-auth, sticky-svc, integrations, auth, email-worker) locked 0.4.3; `nix "0.30"` (doc-converter) locked 0.32.0.
5. Checksum sanity: 337 locked crate checksums re-hashed against `~/.cache/bliss-cargo/registry/cache/*.crate`: 337 match, 0 mismatch, 8 not cached (android_system_properties, iana-time-zone-haiku, valuable, windows-core/implement/interface/result/strings) -> the checksums are real; the structure is wrong. Each member's lock `dependencies = [...]` equals the names derived from its Cargo.toml (0 missing, 0 extra) — this is what the docs' static check proved; it did not check versions.
Expected consequence: Cargo should reject the file (package specified twice / lock needs update); with `--locked` every `cargo build/test/clippy` in CI and in all 12 Dockerfiles (`cargo build --release --locked`) fails. Fix is a regenerated lock on a dev host (docs already say "the dev host must regenerate and diff"). NOT VERIFIED — REQUIRES ISOLATED VALIDATION (Cargo not run).

#### 4.4 deny.toml / audit
- `deny.toml`: advisories ignore `RUSTSEC-2026-0543` (chrono unmaintained) with reason "only through rskafka" — false: `rskafka` is not in the lock; chrono's direct dependents are `integrations-svc` and `telemetry-svc` (lock). `.cargo/audit.toml` ignores `RUSTSEC-2023-0071` (rsa via sqlx-mysql), `-2026-0459` (libsqlite3-sys), `-2026-0543`. `tools/dev/audit.sh:17-22` fails unless chrono's dependent == `rskafka` -> **red** (D-C1 doc admits; owner decision open). `deny.toml` licences: I parsed the licence expression of every locked crate with a cached source (393 crates; 8 not cached) against the allow-list: **0 violations** (aws-lc-sys `ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause …` and ring `Apache-2.0 AND ISC` are satisfiable). `multiple-versions = "warn"`, `unknown-registry/git = "deny"`, sources limited to crates.io. `cargo deny` last run 2026-11-17 (before rdkafka); `MIGRATION_STATUS.md:86` "not rerun after rdkafka".
- `BSL-1.0` allowance comment says it is for xxhash-rust (redis) — fine.

#### 4.5 Dockerfiles (12)
Present for all 12 services (`<svc>/Dockerfile` + `Dockerfile.dockerignore`): auth, billing, doc-converter, email-worker, integrations, messaging, notification, sticky-relay, sticky-svc, task, telemetry, ws-gateway. Common: pinned base digests, `COPY rust-services/ ./`, `cargo build --release --locked -p <svc>` with cache mounts, runtime `debian:trixie-slim@sha256:a72b…`, non-root `app` uid 10001, `ca-certificates libsasl2-2`, `ENTRYPOINT`. Script check: bins installed == bins declared in Cargo.toml for all (messaging: 5 bins; ws-gateway: 3 bins). Migrations copied from the legacy trees (task/auth/sticky/telemetry/integrations/billing/email/messaging `services/<svc>/migrations`; notification `services/notification-svc/internal/db/migrations`) — the `.dockerignore` re-includes those paths. `HEALTHCHECK … <bin> healthcheck` present for 11, each binary implements `healthcheck`.
- **F-D1 (Low-Med)**: `ws-gateway/Dockerfile` has **no HEALTHCHECK and no EXPOSE** (legacy `services/ws-gateway/Dockerfile:70-71` checks `/readyz`); `ws-gateway.rs` has no `healthcheck` subcommand (only `delivery-svc.rs`), and `ws-gateway/deploy/` holds only `docker-compose.redrive.yml` (no service overlay), so the prod deploy health gate would not see the container's health. auth-svc also has no `deploy/docker-compose.rust.yml` overlay (10 other services have one).
- `messaging-svc/Dockerfile:1` and `billing-svc/Dockerfile` state "written without a build; never built"; the other 9 have no build evidence either (only doc-converter and sticky-relay images were built and exercised, pre-rdkafka for the relay). `**/tests` and `**/*.env` are excluded from contexts (fine; no `[[test]]`/build.rs/`include_str!` outside tests in src).
- Native libs: see 1.5 (implicit g++/make/perl from base image). `rust-toolchain.toml` 1.100.0 resolves because the official `rust:` image installs the toolchain under its versioned name (host layout confirms).
- Reproducibility: apt packages unpinned; first build downloads crates (no vendoring).

#### 4.6 CI `.github/workflows/rust-services.yml` (repo root, untracked)
Header: "STATUS: written alongside the code and NOT yet executed on GitHub runners". Triggers: push to `Prod-Sid` and PRs touching `Bliss-Work/rust-services/**`, doc-converter, shared crypto, `services/*/migrations/**` (does not match notification's `internal/db/migrations`), sticky-relay/svc, `services/shared/**`. Jobs:
1. `checks`: build toolchain image, `fmt --check`, `clippy --workspace --all-targets --all-features --locked -D warnings`, `test --workspace --locked`, `test -p bliss-error --features axum`, `cargo deny check`, `tools/dev/audit.sh`. Will fail today on: lock (X-01), `ws-gateway/src/frames.rs:138` expect (X-05), audit.sh (X-04), rustfmt (docs: "not clean on rerun" and ~69k new unformatted lines written without rustfmt).
2. `doc-converter`: builds legacy+Rust image, sandbox checks, parity, Python suite.
3. `shared-crates`: bliss-db PG suite, crypto interop (needs legacy auth-svc image), kafka broker suite, redis suite, authz live, auth live.
4. `sticky-relay`: legacy vs Rust image parity (plain + outage).
Missing: image builds for the other 10 services; any `run-postgres-tests.sh` / `run-redis-tests.sh` / `run-kafka-tests.sh` / `run-differential.sh` of task, telemetry, integrations, billing, email-worker, notification, sticky-svc, ws-gateway (22 scripts exist in-tree, 6 are wired); no SBOM/trivy; no `cargo audit` on schedule; action SHAs/versions (`checkout v7.0.1`, `build-push v7.4.0` …) NOT VERIFIED (no network). `defaults.run.working-directory: Bliss-Work` + `tools/dev/cargo.sh` mounts `../services` read-only — fine. CI has never run.

#### 4.7 tools / dev
`tools/dev/cargo.sh` (docker-run wrapper, resource caps, non-root) and `tools/dev/audit.sh` only. Parity/loadgen tools build as workspace members (`response-diff` 32 tests, `golden-capture` 15, `parity-runner` 7, `loadgen` 0).

---

## Per-entry static build findings

### Entry 1 — auth-svc

#### Build-readiness static findings
- `lib.rs` `pub mod` list (37 modules) all have files; every `routes/*` module in `routes/mod.rs` exists; no orphan `.rs`.
- Crates used in source (`axum`, `base64`, `bliss-*`, `form_urlencoded`, `hmac`, `metrics`, `metrics-exporter-prometheus`, `redis`, `regex`, `reqwest`, `ring`, `serde`, `serde_json`, `sha1`, `sha2`, `sqlx`, `thiserror`, `tokio`, `tracing`, `tracing-subscriber`, `uuid`, `argon2`, `getrandom`) are all declared in `auth-svc/Cargo.toml`; declared but unused: `futures-util`, `percent-encoding` (and dev `http-body-util`, `tower` — no tests use them).
- 55 shared-crate symbols the service imports (`bliss_db::{Db,Tx,Tenant,OrgId,SystemPurpose,migrate::run,require_forced_rls,spawn_pool_gauges,pool_for_migrations}`, `bliss_outbox::OutboxTx::{try_advisory_lock,claim,mark_published,quarantine_oversize,record_publish_failure}`, `bliss_authz::{AuthzGuard,GuardOptions,FailFastPolicy,py_str,truthy,py_repr}`, `bliss_auth::{jwt,jwks}`, `bliss_kafka::{Producer,Partitioner::Murmur2,Consumer,StuckTracker,classify_postgres_error}`, `bliss_http_metrics::{instrument,install_recorder}`, `bliss_error::request_id::*`, `bliss_config::py::*`, `bliss_crypto::*`) exist by name (grep). Signatures spot-checked only for `bliss-outbox` and `begin_system`; everything else NOT VERIFIED.
- Cargo features: `bliss-db "system-scope"`, `bliss-crypto "postgres"`, `bliss-error "axum"` exist. `redis = "1.8"` features `script,tokio-comp,tokio-rustls-comp` and `redisx.rs:49-52` (`AsyncConnectionConfig::set_connection_timeout/response_timeout`, async closures) are API recalled from memory (the repo's own list, `UNVALIDATED_SOURCE_CHANGES.md:29`, flags `redisx.rs`).
- `Cargo.lock`: `auth-svc` package present (165-206) with deps equal to `Cargo.toml` (checked), but see F-auth-02 for the lock's overall state.
- `rust-version = "1.100"` / toolchain `1.100.0` pinned (`rust-toolchain.toml`); `edition 2024`. Not verified that this toolchain exists on the dev host.
- Lints: workspace `unwrap_used/expect_used/panic = warn`, CI uses `clippy -D warnings`; non-test `expect` only on static regexes (`middleware.rs`, `aeiv.rs`). `entry_hash` takes 8 args (threshold 8, `clippy.toml`) borderline.
- Dockerfile: builds `-p auth-svc --locked` from repo root; copies migrations; healthcheck `/app/auth-svc healthcheck`; user uid 10001 (same as legacy). `.dockerignore` re-includes whole `services/auth-svc` (Python source in the build context, harmless).


### Entry 2 — billing-svc

#### Build-readiness static findings
* All `mod` declarations resolve (script over lib.rs, store/mod.rs, routes/mod.rs: 0 missing). No `use <crate>::` of an undeclared dependency (heuristic script over src+tests: 0 findings). All Cargo.toml dependencies exist in Cargo.lock; billing-svc lock entry dependency list matches Cargo.toml (lock:311-340).
* Shared-crate APIs referenced from `main.rs` exist (`AuthzGuard::from_env`, `FailFastPolicy::RearmOnReject`, `migrate::run_with_lock_key`, `spawn_pool_gauges`, `describe_metrics`, `http_metrics::install_recorder/instrument`, `Authenticator::verify_bearer`, `OutboxWorker::new/spawn`, `KafkaPublisher::partitioner`); signatures not type-checked.
* `store/outbox.rs:27` binds a `String` into `CAST($4 AS jsonb)`; `bliss-outbox` needs sqlx `json` feature that the workspace sqlx declaration lacks (REQUESTS.md:25-29 flags it). NOT VERIFIED.
* `clippy` runs with `unwrap_used = warn` + `-D warnings` in CI; lib code uses `Result`; not checked line by line.
* Everything else is NOT VERIFIED, REQUIRES ISOLATED VALIDATION (types, borrows, axum 0.8 `MethodRouter::fallback` with a zero-argument closure returning `Ready<Response>` at `routes/mod.rs:87-90`, handler extractor ordering).


### Entry 4 — email-worker

#### Build-readiness static findings
* `lettre` undeclared (F-email-01/02). All other `use` roots are declared (heuristic script). All `mod` files exist. `[lib]`/`[[bin]]` paths exist. `bliss-redis` APIs used exist (`RedisConfig{url,connect_timeout,response_timeout}` at `bliss-redis/src/lib.rs:52-56`, `zrangebyscore` :226).
* `Cargo.toml:18-22` feature comment instructs a manual edit (`smtp-lettre = ["dep:lettre"]` + `[dependencies] lettre`) that would also require a new lock entry plus transitive crates (hundreds of lines) which cannot be hand-written reliably. NOT VERIFIED.
* `testkit.rs` is `#[cfg(test)] pub mod` (`lib.rs:38-39`): fine.


### Entry 6 — Entry #6 integrations-svc (Python/FastAPI)

#### Build-readiness static findings
- `mod` declarations in lib.rs (25 modules incl. `legacy_exact`, `trace`, `structlog_layer`) resolve to files. `provider/mod.rs` has gmail, http, microsoft, oauth, slack.
- Cargo.toml dependencies are in the lock's package entry (incl. chrono 0.4.45, present), but the entry lists `base64 0.22.1` and `getrandom 0.3.4`, which have no package (F-X-01).
- `use crate::internal as internal_routes` pattern: app.rs references `internal_routes::internal_send` (app.rs:116); module `internal` exists (internal.rs) - confirm the alias exists in app.rs imports (not re-verified; compile needed).
- Dockerfile: cmake installed, `--locked`, copies legacy migrations to /migrations.


### Entry 7 — messaging-svc

#### Build-readiness static findings

- All `pub mod` in `R/src/lib.rs:7-33` and `R/src/store/mod.rs:11-37` have files; the 4 extra bin targets (`R/Cargo.toml:18-34`) have files; `main.rs` is the `messaging-svc` bin and `lib.rs` crate name `messaging_svc` matches `use messaging_svc::...`.
- Workspace: member present (`rust-services/Cargo.toml:35`); `Cargo.lock:1736` has a `messaging-svc` package whose dependency list equals `R/Cargo.toml` (axum, bliss-{auth,authz,config,crypto,db,http-metrics,internal-auth,kafka,observability,redis}, hmac, metrics, metrics-exporter-prometheus, reqwest, serde, serde_json, sha1, sha2, sqlx, thiserror 2.0.21, tokio, tracing, tracing-subscriber, uuid). The lock entry is hand-written, never verified by Cargo (`UNVALIDATED_SOURCE_CHANGES.md:8`); the Dockerfile builds with `--locked` so any mismatch fails the build.
- Imports vs declared deps: only declared crates are used (`use` scan: axum, serde, serde_json, sqlx, tokio, uuid, sha2, sha1, hmac, bliss_*, metrics_exporter_prometheus); `time::`/`http::` hits are `crate::http`, `std::time`, `tokio::time`, `bliss_observability::time`. `R/Cargo.toml` `[lints] workspace = true` -> clippy `todo`/`unimplemented` deny (`rust-services/Cargo.toml:90-92`); CI uses `-D warnings` so any warning fails.
- Symbol existence spot check (not exhaustive): `Db::require_forced_rls`, `spawn_pool_gauges`, `migrate::run_with_lock_key`, `begin_system`, `PrivilegedRolePolicy`, `StuckTracker::{on_batch_fetched,on_commit,on_shutdown}`, `AuthzGuard::build`, `org_suspended`, `Redis::open`, `RedisConfig`, `Env::{from_process,from_pairs}`, `UtcTime::{rfc3339_millis,rfc3339_nano}`, `CryptoError::is_unavailable`, `Authenticator::verify_bearer`, `bliss_http_metrics::go::{builder,instrument}` all exist in the shared crates. Cargo features: `sqlx` features are `runtime-tokio, tls-rustls-ring-native-roots, postgres, uuid` only (no `json`/`chrono`); the Rust code does not use `sqlx::types::Json`/chrono (grep: none), consistent. `reqwest` has `json` + rustls but not `stream`; code uses `response.chunk()` (`maps.rs:162`, `preview.rs:163`) which is available without `stream`. These are not compile proofs.
- Dockerfile: builds with `--locked -p messaging-svc`, copies migrations to `/migrations`, `useradd --uid 10001` same uid as Go image, `VOLUME /var/lib/blisswork/media`; `Dockerfile.dockerignore` excludes `**/tests`, which is fine for `cargo build`. Healthcheck problem: F-MSG-11. NOT VERIFIED - REQUIRES ISOLATED VALIDATION: that the crate compiles (edition 2024 / rust-version "1.100" in workspace manifest), clippy `-D warnings`, `rdkafka cmake-build`.


### Entry 8 — notification-svc

#### Build-readiness static findings
* All `mod` files exist; all `use` roots declared (heuristic script: 0 findings); every Cargo.toml dependency present in Cargo.lock incl. `ring 0.17.14`, `percent-encoding`, `http-body-util`, `tower` (dev); notification-svc lock entry :1868-1893 matches the manifest.
* `bliss_http_metrics::go::install_recorder` exists (`bliss-http-metrics/src/lib.rs:119,160`).
* `ring::digest::SHA1_FOR_LEGACY_USE_ONLY` used for UUIDv5 (`consumer.rs:~115`); present in ring 0.17 by my knowledge, NOT VERIFIED against the vendored source (no registry access).
* The hand-written lock and un-compiled axum 0.8 layer typing are the main unknowns (UNVALIDATED_SOURCE_CHANGES "highest compile-risk" list omits notification-svc, but ring/RSA and the middleware stack are untested).


### Entry 10 — Entry #10 sticky-relay (Go to Rust)

#### Build-readiness static findings
- Cargo.toml deps (bliss-config, bliss-kafka, bliss-observability, bytes, hyper, hyper-util, reqwest, serde_json, tokio, uuid, http-body-util) all appear in the lock's sticky-relay package entry. The lock itself is corrupt (F-X-01) and the Kafka path now needs cmake (Dockerfile installs it). `mod` files all present (lib.rs: config, emit, gotime, health, metrics, pins, relay, sweep).
- tests/data/relay_golden.json present (1.5 MB); the Dockerfile.dockerignore excludes tests, so the build context has no test data (fine).


### Entry 11 — Entry #11 sticky-svc (Python/FastAPI)

#### Build-readiness static findings
- Cargo.toml deps (axum, bliss-auth/authz/config/observability/db/error/http-metrics/internal-auth/kafka/outbox/redis, form_urlencoded, getrandom, http-body, metrics, metrics-exporter-prometheus, serde, serde_json, sqlx, tokio, tracing, tracing-subscriber, thiserror, uuid; tower dev) equal the lock's sticky-svc dependency list, but the list references `getrandom 0.3.4` which has no package entry (F-X-01).
- `mod` declarations in lib.rs (app, config, docs, domain, http_size, maintenance, middleware, structlog_layer, trace, workers) all resolve to files; `lib.rs` sets `recursion_limit = 1024` for the large `json!` in docs.rs.
- bliss_observability symbols used (`log::Logger::structlog`, `metrics::CONTENT_TYPE`) exist at freeze; `bliss_kafka::partitioner::Partitioner` exists only in the post-freeze edit.
- Dockerfile installs cmake and builds `--locked`; Dockerfile.dockerignore excludes `**/tests`.


### Entry 12 — task-svc

#### Build-readiness static findings
* All 27 `pub mod` in `src/lib.rs` have a file; `main.rs` bins: `task-svc` only; `[lints] workspace = true`.
* Every external crate used in `src/` and `tests/` is declared in `task-svc/Cargo.toml` (checked axum, base64, bliss_*, reqwest, serde*, sha2, sqlx, tokio, tracing(-subscriber), thiserror, uuid, metrics_exporter_prometheus) and present in `Cargo.lock`. `uuid` features `v4,v7,serde` requested (`Cargo.toml:34`); lock entry lists the needed deps.
* No `unwrap/expect/panic/unreachable` in non-test code (scan of every `src/*.rs` up to its `#[cfg(test)]`), consistent with the workspace clippy denials; `clippy -D warnings` result itself is NOT VERIFIED.
* Rust 2024 let-chains (`if let .. && ..`, e.g. `middleware.rs:146`) require edition 2024 + toolchain 1.100.0 (`Cargo.toml:42-43`, `rust-toolchain.toml`) — consistent on paper only.
* Unchecked axum assumptions the author lists (`MatchedPath` available inside route-layer middleware; matchit priority/backtracking). NOT VERIFIED.
* Dockerfile builds `cargo build --release --locked -p task-svc`, copies `services/task-svc/migrations` to `/migrations` (CWD of Docker context = `Bliss-Work/`), runs as uid 10001, healthcheck binary subcommand. Never built in this tree revision.


### Entry 13 — telemetry-svc

#### Build-readiness static findings
* All 25 `pub mod` in `src/lib.rs` have a file; manifest vs `use` check clean for axum, base64, bliss_*, chrono, reqwest, serde*, sqlx, tokio, tracing(-subscriber), uuid; `Cargo.lock:3300-3326` edges equal `Cargo.toml`; `uuid` features `serde,v4,v5,v7` (lock entry lists `sha1_smol`, `getrandom`). `new_v5` used at `beacon.rs:434`, `activity.rs:138`, `intervals.rs:463`.
* `chrono` is a direct dependency (D-C1 open; F-telem-03). No `sqlx` `chrono` feature is requested and no `bind(chrono..)` found (timestamps handled as text/SQL), consistent.
* No `unwrap/expect/panic` in non-test code (scan).
* `tests/run-postgres-tests.sh` names `postgres, settings, beacon, analytics, timeline, consumer` — all exist; `run-redis-tests.sh` exists. Never run.
* HTTP layer order (outermost first) CORS > security headers > request id > body cap (413) > principal > rate limit > 404/405 mapper (`http_layer.rs:64-77`) matches legacy `main.py` registration comments; `bliss_http_metrics::instrument` outermost (`main.rs:104`).


### Entry 14 — ws-gateway

#### Build-readiness static findings
**F-build-01 | High | build | `rust-services/Cargo.lock` in the working copy is corrupted** - `W/rust-services/Cargo.lock` (mtime 2026-11-23 09:33:22, sha256 `aca12a66...`; the production-checkout lock `/home/blisswork/projects/Bliss-Work/Bliss-Work/rust-services/Cargo.lock` sha `fde785e2...` equals the handoff `SHA256SUMS.txt:129` and has 0 duplicate package entries). In the working copy: 23 `name+version` pairs occur twice (e.g. `base64 0.23.1` at lines 293 and 299 with identical checksum, `thiserror 2.0.21` at 3342/3351, `windows-targets 0.52.6`, `rand 0.10.4`, `syn 3.0.10`, ...); dependents still reference the versions whose package header was overwritten: `ws-gateway` depends on `"base64 0.22.1"` (`Cargo.lock:4143`, 17 other refs) but no `base64 0.22.1` package exists (the original lock has 0.22.1 at line 249 and 0.23.1 at 255), and one package references `"thiserror 1.0.69"` that no longer has an entry. Also hand-added entries (e.g. `auth-svc` block at ~165-208). cargo will reject this lock (duplicate package id / missing dependency) and `--locked` cannot repair it. This blocks `R/Dockerfile:12` (`cargo build --release --locked`) and CI (`rust-services.yml:70-72`) for every workspace member, not only ws-gateway. Evidence: read + diff against production-checkout lock. (Cross-cutting: report to coordinator.)

Other static checks (all by script/grep, not a compiler):
- `lib.rs` declares 28 `pub mod`; `ls src` has exactly 28 matching files; none missing, none undeclared. Bins: `src/bin/{ws-gateway,delivery-svc,outbox-redrive}.rs` all present; Dockerfile `--bin` names match.
- Every `use crate::x::{..}` / `use ws_gateway::x::{..}` item and every inline `ws_gateway::x::y` / `crate::x::y` path (72 distinct) resolves to a `pub` item in the target module (script `scratchpad/chk06.py`, 0 misses). All `ws_metrics::*`, `metrics::*` (`m::`), `renew::*`, `frames::*`, `presence_store::*` identifiers used by the bins exist as `pub`.
- External shared-crate references exist: `bliss_auth::resilience::random_fraction`, `bliss_config::py::is_production`, `bliss_http_metrics::go::{instrument,builder}`, `bliss_internal_auth::{HEADER,matches}`, `bliss_kafka::{consumer::{Consumer::with_offset_reset,recv_batch,commit_offset},producer::{Producer::client_id,publish},stuck::StuckTracker,security}`, `bliss_redis::{Redis::open_with_tls,subscribe,replay_outbox,presence_*,append_outbox_pipeline,zrangebyscore_pipeline,get_pipeline,TlsOptions}`; `Authenticator.guard` is `pub`.
- Duplicate/conflicting definitions across the concurrent-session split: none found (single definition of `Job` per module: `retrier::Job` and `router::Job` are distinct types imported separately; `node_key` exists in both `peer.rs:81` and `bin/ws-gateway.rs:1064` with identical bodies - harmless duplication).
- Cargo.toml deps vs usage: `axum 0.8` (ws/json/http1/tokio; `middleware` default), `base64 "0.22"` (lock mismatch above), `ring 0.17`, `url 2`, `futures-util`, `uuid{v4}`, `serde_json{raw_value}` (required by `RawValue`, present), clap (workspace derive), `tracing-subscriber{env-filter,json}` (both used). `serde` workspace has only `derive` (no `rc`) - handled by `pushclient.rs:35` custom serializer, the only `Arc<RawValue>` serialization.
- Edition 2024 `let ... && let` chains used (e.g. `bin/ws-gateway.rs:208-209,1038-1039`, `pushclient`...) require the workspace `rust-version = "1.100"` (`rust-services/Cargo.toml:43`) - unusual value; confirm toolchain pin (`rust-toolchain.toml`) on the dev host.
- NOT VERIFIED: trait-bound/lifetime correctness of the async-fn-in-trait uses (`PresenceChecker`, `BlockChecker`, `Deliverer`, `RetryHandler`, `SessionCloser`), `redis` 1.x API in `open_with_tls`, ring API signatures; none compiled.


### Entry 15 — delivery-svc

#### Build-readiness
See F-build-01 (lock). `bin/delivery-svc.rs` locals named `metrics` coexist with the `metrics` crate (`metrics::gauge!` resolves in the type namespace; OK). Imports resolve (script).


### Entry 16 — outbox-redrive

#### Build-readiness
`use ws_gateway::{delivery::park_topic_from_env, redrive::{...}, router::{Keys, OUTBOX_MAX_ENTRIES, OUTBOX_TTL_SECONDS}}` all `pub` and present. `rdkafka` APIs used: `fetch_metadata`, `fetch_watermarks`, `assign`, `recv`, `topic_metadata.error()`, `TopicPartitionList::add_partition_offset` (standard). `tracing_subscriber::fmt().json().try_init()` OK (json feature). F-build-01 applies.


---

## Merged record: TEST_COVERAGE_AND_EVIDENCE

> **Former file:** `docs/migration/rust/analysis/TEST_COVERAGE_AND_EVIDENCE.md` (last modified 2026-11-25, SHA-256 `a0558c1dc5f461e1…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

What tests exist, whether any execution evidence exists, and which source revision that evidence covers.

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---
## Summary

* **Executed successfully, on a revision that no longer exists unchanged:** shared crates (`bliss-crypto`, `bliss-db`, `bliss-error`, `bliss-config`, `bliss-observability`, `bliss-internal-auth`, `bliss-redis`, `bliss-authz`, `bliss-auth`, `bliss-kafka`), tools, doc-converter, sticky-relay, integrations-svc differential — all dated 2026-11-17/18 (`docs/migration/rust/evidence/**`, file mtimes = freeze). `bliss-kafka` (producer/partitioner), `bliss-redis` (TLS), `bliss-outbox-worker` changed afterwards and were never recompiled; `bliss-authz`/`bliss-auth` live tests depend on the changed `bliss-redis`.
* **Written, never run:** every service source added/changed on 2026-11-23 — auth (98+2 tests, no `tests/`), billing (50+5), email-worker (46+35), notification (33+8), messaging (165+3, **no DB/Redis/Kafka suite**; legacy has 102 DB test files), task (96+37), telemetry (99+27), ws-gateway (184+29), sticky-svc (22+5), plus `bliss-http-metrics`, `bliss-outbox`, `bliss-outbox-worker`.
* **Skipped by design:** 134 `#[ignore]` tests, 87 of which need a throwaway PostgreSQL (`tests/run-postgres-tests.sh`).
* **Blocked by missing infrastructure:** no dev host with Rust has been used; the prod host must not build (Kafka disk-full incident 2026-11-20). Real-provider (Google/Microsoft/Slack/FCM/Razorpay/LiveKit), Vault, S3, SMTP and NATS tests do not exist.
* **Blocked by owner decision:** D-T1 resolver differential (task/messaging/telemetry), D-01 RLS suite, D-06 bucket compatibility, BW2-03 crypto corpus, KMS, region-bridge.
* **Missing entirely:** HTTP-level assembled-stack tests for most services (billing `tower`/`http-body-util` dev-deps absent), WebSocket tests, security tests (JWT forgery/CSRF/replay), failure-recovery and concurrency tests for outbox single-drainer, refresh-reuse matrix, broker outage; Docker builds for 10 of 12 services; CI has never run on GitHub and its `checks` job would fail today (lock, `frames.rs:138` `.expect`, `audit.sh`, email-worker `--all-features`).
* **Historical claims in docs without artifact (DOC-ONLY):** ws-gateway "cargo check/test/clippy/docker/container smoke PASS (9 gateway lib tests, 5 binary tests)" (`ws-gateway-migration.md:116-136`), sticky-svc gate tables (316 tests, 7-scenario live matrix, 11/11 JWT parity), task-svc/telemetry "History" lines, `UNVALIDATED_SOURCE_CHANGES.md:5` "static lock check 0 problems" (contradicted by the lock).
* **Evidence binding rule applied:** an artifact was treated as covering a source file only if the artifact predates no later edit of that file; evidence files record no source hashes anywhere, so *none* is cryptographically bound to a revision.

---


### 5. Test inventory (static counts; `#[test]` / async `#[tokio|sqlx::test]` / `#[ignore]`)

| Member | tests | async | ignore | tests/ files | run-*.sh | Execution evidence (date; covers rev?) |
|---|---|---|---|---|---|---|
| bliss-crypto | 31 | 47 | 1 | 5 | interop | OK 11-17/18 (real Python both ways, real PG8) |
| bliss-db | 12 | 20 | 0 | 4 | run-db-tests | OK 11-17 + rerun 11-18 (PG17) |
| bliss-error | 6 | 4 | 0 | 2 | — | OK 11-18 |
| bliss-config | 17 | 0 | 0 | 1 | — | OK 11-18 |
| bliss-observability | 20 | 1 | 0 | 1 | — | OK 11-18 |
| bliss-http-metrics | 7 | 0 | 0 | 0 | — | **Written-never-run** |
| bliss-kafka | 15 | 9 | 10 | 2 | run-broker | OK 11-18 **pre-rdkafka** (stale); TLS/rebalance never |
| bliss-internal-auth | 3 | 0 | 0 | 1 | — | OK 11-18 |
| bliss-redis | 0 | 6 | 7 | 1 | run-redis | 6 live OK 11-18; source since changed |
| bliss-authz | 3 | 5 | 2 | 1 | run-live | OK 11-18 (depends on changed bliss-redis) |
| bliss-auth | 3 | 11 | 1 | 3 | run-live | OK 11-18 (same) |
| bliss-outbox | 3 | 0 | 0 | 0 | — | **Written-never-run**; no DB test |
| bliss-outbox-worker | 2 | 0 | 0 | 0 | — | **Written-never-run** |
| doc-converter | 41 | 14 | 0 | 1 | 3 parity | OK (evidence/doc-converter 2026-11-17; docker sandbox, parity) |
| sticky-relay | 21 | 12 | 0 | 2 | system-parity | OK 11-18 plain 26/26 + outage 9/9, **pre-rdkafka** |
| sticky-svc | 22 | 5 | 3 | 3 | pg, redis, kafka, differential | Written-never-run (no evidence file) |
| task-svc | 96 | 37 | 35 | 11 | pg | Written-never-run |
| integrations-svc | 41 | 38 | 33 | 6 | pg, differential | differential 16 scenarios/215 steps, 0 unexpected (undated; 26 "accepted"); PG suite no evidence |
| ws-gateway | 184 | 29 | 2 | 1 | redis | Written-never-run |
| telemetry-svc | 99 | 27 | 22 | 7 | pg, redis | Written-never-run |
| auth-svc | 98 | 2 | 0 | 0 | — | Written-never-run; no integration suite |
| billing-svc | 50 | 5 | 6 | 1 | pg | Written-never-run |
| email-worker | 46 | 35 | 5 | 1 | pg | Written-never-run |
| notification-svc | 33 | 8 | 7 | 2 | pg | Written-never-run |
| messaging-svc | 165 | 3 | 0 | 1 | — | Written-never-run; no DB/Redis/Kafka suite |
| tools (4) | 38 | 16 | 0 | 0 | — | OK 11-18 (`workspace-tests.txt`) |
Totals (grep): 1,056 `#[test]`, 334 async tests, 134 `#[ignore]` (87 "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh").
Evidence dir contents (`docs/migration/rust/evidence/`): `phase0/` (8 files 2026-11-17/18), `doc-converter/` (2026-11-17), `sticky-relay/` (system parity), `integrations-svc/differential/`. All files carry the freeze mtime. Last whole-workspace run: 2026-11-18 (`MIGRATION_STATUS.md`: 316 passed, 21 ignored, **18 workspace packages**; workspace is now 29 members, ~69k new lines uncompiled). `cargo metadata … 18 packages`/"`cargo check --workspace` PASS" therefore does not cover any of auth, billing, email-worker, messaging, notification, and not the post-11-18 changes to the other services.
Categories at workspace level: unit (partly OK, stale), integration/db/rls (shared crates OK 11-17/18; services never run), redis (crates OK; services never), kafka (stale), http/ws (none run), security (kafkaauth matrix stale), differential (integrations only; sticky-svc script exists, no evidence), failure/concurrency (outage parity relay only), docker (2 images), CI (never).

---

## Per-entry test and evidence status

### Entry 1 — auth-svc

#### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run: 100 inline tests (keys round-trip vs `bliss_auth::jwt::decode`, TOTP RFC vectors, audit hash, rate-limit table, origin/CORS, state machine, archive chain) — no run log |
| integration / db / rls | Missing (no `tests/`, no `run-postgres-tests.sh` for auth-svc) |
| redis | Missing for auth-svc (shared `bliss-redis`/`bliss-authz` live tests exist, evidence/phase0 2026-11-18, predates auth-svc) |
| kafka | Missing for auth-svc (shared `bliss-kafka` broker test only; murmur2 vectors = Python port, Rust unrun per `UNVALIDATED_SOURCE_CHANGES.md:29`) |
| http / ws | Missing |
| security | Missing (no JWT-forgery, CSRF, lockout, replay tests executed) |
| differential / parity vs legacy | Missing (no `.parity-out`; `docs` list parity tests as remaining work #1) |
| failure / concurrency | Missing (refresh-reuse matrix, outbox single-drainer, authz propagation 503 untested) |
| docker | Written-never-built (`Dockerfile`) |
| CI | No auth-svc job; workspace `--locked` jobs cannot pass given F-auth-02 |


### Entry 2 — billing-svc

#### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (50 `#[test]` in 19 files) |
| integration/db | Written-never-run (`tests/postgres.rs`, 5 `#[ignore]`; runner script `tests/run-postgres-tests.sh` never executed) |
| rls | Missing (no policies exist; phase0 evidence shows 0 policies) |
| redis | Missing |
| kafka | Missing (no outbox/partitioner test in this crate; shared-crate evidence stale, see cross-cutting) |
| http | Missing |
| ws | n/a |
| security | Missing (no HMAC, internal-token, auth-order test over HTTP) |
| differential | Missing (no billing entry in `tools/parity-runner`/`golden-capture` or `evidence/`) |
| failure/concurrency | Missing (advisory-lock interlock with a Python replica untested) |
| docker/CI | Missing (image never built; no workflow job) |


### Entry 3 — Entry #3 doc-converter (Python, stdlib http.server)

#### Test & evidence status
| category | status |
|---|---|
| unit | Executed OK 2026-11-17/18 (45 pass); same 45 names exist now; build inputs changed since |
| integration (hermetic http) | Executed OK 11-17/18 (10 pass); same caveat |
| http/differential vs Python | Executed OK 11-17 (control 62/62; live 62/62; golden 62/62; original Python suite 15/15) |
| security (container sandbox) | Executed OK 11-17 (18/18) |
| failure/concurrency | busy 503, timeout, output cap scenarios executed 11-17 |
| zip fuzz / canary | Missing |
| docker | image built 11-17 (762 MB); not rebuilt since |
| CI | Written, never run on GitHub |


### Entry 4 — email-worker

#### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (77) |
| integration/db | Written-never-run (`tests/postgres.rs`, 4 `#[ignore]`) |
| rls | n/a (no policies; migration apply evidence only, 2026-11-17, phase0) |
| redis / kafka / smtp | Missing (fakes only) |
| http | n/a |
| security | Partial unit (DLQ scrub, header safety) never run |
| differential | Missing (templates, claim semantics) |
| docker/CI | Missing; image would fail at start |


### Entry 6 — Entry #6 integrations-svc (Python/FastAPI)

#### Test & evidence status
| category | status |
|---|---|
| unit (src) | Written-never-run for post-freeze edits (about 40 unit tests across modules) |
| postgres/lifecycle/delivery/oauth_flow (tests/*.rs, 33 `#[ignore]`d) | Written; earlier execution DOC-ONLY (no artifact) |
| differential vs legacy | Executed OK 2026-11-20 (mock providers, 215 steps, 0 unexpected); stale vs current source |
| security/webhook | N/A (no webhooks) |
| real-provider (Google/Microsoft/Slack) | Missing |
| KMS/Vault | Written (mock) in shared crate; never run against Vault; not wired here |
| CI | no integrations job |


### Entry 7 — messaging-svc

#### Test & evidence status

| Category | Status |
|---|---|
| unit | Written-never-run: 168 inline `#[test]`/`#[tokio::test]` across 45 files (e.g. `media.rs`, `livekit.rs`, `recurrence.rs`, `events.rs`, `purge.rs`, `consumer.rs`, `config.rs`) + `tests/contract.rs` (3 tests). Zero execution logs. |
| integration / db / rls | Missing: no PostgreSQL-backed tests (doc `messaging-svc-migration.md` s7: "No PostgreSQL-backed (`#[ignore]`) tests were written"); legacy has 102 `*_db_test.go` incl. RLS (`calls_rls_test.go`), concurrency (`rotate_dek_concurrency_db_test.go`), outbox, consumer, idempotency |
| redis | Missing (no Rust redis test for the name cache; `evidence/redis-live-tests.txt` in `phase0` covers shared `bliss-redis`, not this service) |
| kafka | Missing for this service (`evidence/phase0/kafka-broker-tests.txt` is about the shared crate; evidence dated before the 2026-11-23 messaging sources and not for this crate) |
| http | Written-never-run: unit-level handler helpers only; no router-level test |
| ws | n/a |
| security | Missing (no JWT/internal-token/webhook test beyond `livekit.rs` and `auth.rs` unit tests) |
| differential | Missing: legacy-vs-Rust differential for messaging never run (`REMAINING_IMPLEMENTATION_GAPS.md:11`, matrix row 7); `.parity-out` does not exist |
| failure / concurrency | Missing (no outbox-failure, consumer-retry, DEK-race, sweeper-concurrency test) |
| docker | Written-never-built (`R/Dockerfile` header: "written without a build; never built") |
| CI | Configured workspace-wide (`.github/workflows/rust-services.yml`: clippy `-D warnings`, `cargo test --workspace`); no run record for this crate |
| Evidence/source revision | None. Every messaging source file mtime is 2026-11-23 08:31-09:33Z; `Cargo.lock` 09:33:22Z. The newest evidence directories (`doc-converter`, `integrations-svc`, `sticky-relay`, `phase0`) do not cover messaging-svc source and, by mtime ordering, predate or ignore it. Nothing transfers. |


### Entry 8 — notification-svc

#### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (35 `#[test]` in 11 files: api 7, push 5, text 4, gojson 4 ...) |
| integration/db | Written-never-run (`tests/postgres.rs`, 6 `#[ignore]`; common/mod.rs) incl. device-token move, org purge, cross-org read after switch, poison isolation |
| rls | n/a (no policies). Not even in the phase0 migrations evidence |
| kafka | Missing (batch/seek/DLQ loop untested against a broker) |
| http | Partial unit (`api.rs` 7 tests, using `tower`/`http-body-util` dev-deps) never run |
| security | Missing |
| differential | Missing (no notification entry in parity tooling or `evidence/`) |
| docker/CI | Missing |
Legacy: ~87 Go test funcs.


### Entry 10 — Entry #10 sticky-relay (Go to Rust)

#### Test & evidence status
| category | status |
|---|---|
| unit/oracle (planner, event bytes, partition, RFC3339, HTTP client) | Executed OK 2026-11-18 (17 + 7); sources unchanged since freeze; partition test goes through bliss-kafka `hash_partition` which was edited in the same file |
| sweep loop | Executed OK 11-18 (9) |
| kafka broker (shared crate) | Executed OK 11-18T06:13Z (9/9); producer edited since |
| system parity vs Go | Executed OK 11-18 (26/26 plain, 9/9 outage); client unrecorded |
| TLS/SASL_SSL | Missing |
| CI | Written, never run |
| shadow (`DRY_RUN` cycle) | Missing |


### Entry 11 — Entry #11 sticky-svc (Python/FastAPI)

#### Test & evidence status
| category | status |
|---|---|
| unit (src) | Written-never-run since edits (23 unit tests; earlier "10 pass" claim is pre-change and DOC-ONLY) |
| postgres / rls / kafka / redis (tests/*.rs + run-*.sh) | Written; earlier runs DOC-ONLY; ignored by default |
| http differential (tests/differential) | Written; no artifacts |
| security / failure / concurrency | Missing or DOC-ONLY |
| docker | image build DOC-ONLY (phase-2 era) |
| CI | no sticky-svc job |


### Entry 12 — task-svc

#### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (99 in `src/`: calendar, deadline_rules, deferred, validate, middleware, config, create, export, analytics...) |
| integration (PG) | Written-never-run, all `#[ignore]` (postgres, comments, reassign, availability, deadlines, schedules, analytics_export, participants, internal, consumer) via `tests/run-postgres-tests.sh` |
| db / rls | Written-never-run (`tests/postgres.rs` FORCE RLS; comments RLS). Migration-runner FORCE evidence exists for an older bliss-db revision (`evidence/phase0/postgres-suites.txt`) |
| redis | Missing (limiter has an in-process unit test only) |
| kafka | Missing (no broker test; consumer logic tested through PG handler tests only) |
| http (assembled stack) | Missing |
| ws | n/a |
| security | Missing as a category (internal token and cross-org tests exist inside PG tests, unrun) |
| differential / golden / parity runner | Missing for task-svc (tools exist in `rust-services/tools/` but no task-svc fixtures) |
| failure / concurrency | Written-never-run (`deadlines.rs`: four racing sweepers; `reassign.rs`: double click) |
| docker | Missing (image never built at this revision; older image build claimed in docs) |
| CI | Workspace `checks` only, never executed on GitHub |
Evidence date vs source: the only execution evidence is dated 2026-11-17/18 and covers shared crates / the migration runner; every task-svc source file under audit has mtime 2026-11-23 05:33–08:37Z (newer), so none of it transfers.


### Entry 13 — telemetry-svc

#### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (105 in `src/`: trace, ratelimit, http_layer, interval_wire, config, validate, reconcile ...) |
| integration PG | Written-never-run, `#[ignore]` (postgres, settings, beacon, analytics, timeline, consumer) |
| rls | Written-never-run (`tests/postgres.rs`); migration-runner FORCE evidence dated before the current code |
| redis | Written-never-run (limiter test moved into `ratelimit.rs`, `run-redis-tests.sh`) |
| kafka | Missing (consumer test is PG-level only) |
| http (assembled) | Missing — the doc admits it |
| security / differential / golden | Missing |
| failure / concurrency | partial: `tests/consumer.rs` poison-row isolation written, unrun |
| docker / CI | Missing / workspace checks only; audit step expected RED (F-telem-03) |
Earlier compiled slice (intervals ingest, settings read, 60/min limiter; "cargo check, clippy, 5 unit tests, PG/Redis runs passing") is described in `telemetry-svc-migration.md:186-189`; no log of it is in the repo evidence directory and the code has since changed substantially — treat as no evidence.


### Entry 14 — ws-gateway

#### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run for current source (213 tests; frames 21, signalling 17, contract 18, renew 14, presence_service 13, router 13, push 10, peer 10, ...) |
| integration (Redis) | Written-never-run: `tests/redis.rs` 2 `#[ignore]` tests + `tests/run-redis-tests.sh` (uses docker; not run by me). Doc claims 1/1 PASS for an older revision, no artifact |
| http / ws | Written-never-run: `bin/ws-gateway.rs` tests (8 `#[tokio::test]`, local JWKS + tokio-tungstenite). Doc claims "5 binary tests passed" for an older revision, no artifact |
| db / rls | n/a (no DB) |
| kafka | Missing (no broker test for fanout/revoke/route consumers) |
| security | Partial unit tests (push.rs replay/downgrade, origin) never run |
| differential Go/Rust | Missing (doc admits none) |
| failure/concurrency/docker/CI | Missing; CI workflow untracked and workspace-wide; docker build claim in docs has no artifact |
Evidence dirs searched: `docs/migration/rust/evidence/{doc-converter,integrations-svc,phase0,sticky-relay}` - none mentions ws-gateway/delivery/redrive. Source mtimes: bin and most modules stamped 2026-11-23 05:33:25 (freeze copy time), router/park/contract/metrics/pushclient/fanout/delivery/route_consumer 08:17-08:19, Cargo.lock 09:33. Any older run predates all of these.


### Entry 15 — delivery-svc

#### Test & evidence
Unit tests in router (13), park (8), pushclient (3), contract (18), delivery (2), route_consumer (2), fanout (5), retrier (2), commit_tracker (5): Written-never-run. Kafka/rebalance/outage/parking: Missing. Redis pipeline partial-failure: Written-never-run (`tests/redis.rs`). Differential vs Go: Missing. No artifact in `docs/migration/rust/evidence/`.


### Entry 16 — outbox-redrive

#### Test & evidence
Unit: `redrive.rs` 4 tests (classify/report), `park.rs` decode refusal tests incl. invalid base64 (`park.rs:290`), `normalize_args` test. Written-never-run. Integration (real Kafka + Redis redrive, crash recovery, replay order): Missing. Dry-run/apply against real topic: Missing. No artifacts.


---

## Merged record: D-01 / D-02 security model: facts for the owner decision

> **Former file:** `docs/migration/rust/analysis/d01-d02-security-model.md` (last modified 2026-11-17, SHA-256 `9bc662f03dedafb5…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Date: 2026-11-17. Scope: `services/billing-svc`, `services/email-worker`, `services/notification-svc`.
Method: file reading and grep only. No `.env*` / `keys/` files read, no docker, no network, no database connection. Nothing under `services/` was modified.
This document states facts and open questions. It does not choose between options A/B/C.

Paths are relative to the project root `Bliss-Work/` (the directory containing `services/`). `file:line` cites are to the working tree as of this date (`docker-compose.prod.yml` has uncommitted edits; cited lines are from the working copy).

### 0. Findings at a glance

1. All three services have zero RLS policies and no `app.org_id` / `app.bypass_rls` / `set_config` / `SET LOCAL` anywhere in code or DDL (grep over each service tree; `docs/migration/rust/evidence/phase0/postgres-suites.txt:28-29` for billing/email, and my own grep for notification-svc, whose status was "not checked" in `docs/migration/rust/MIGRATION_STATUS.md:53`).
2. Each service role is created `LOGIN` without superuser and owns its database's `public` schema (`infra/postgres/init/02-create-roles.sh:82-91`). No role in the repo is granted `BYPASSRLS`. Exception found: the billing staging stack connects as the Postgres bootstrap (super)user (section 1.4).
3. billing-svc: 9 tables carry `org_id`; 1 is tenant-linked only via FK (`credit_purchase_attempts`); `outbox` and 4 config tables carry none. Every end-user query is org-filtered, but there are about 30 by-id / system-wide statements that are not (section 2.2).
4. email-worker: `emaildb` has no tenant column on any of its 3 tables, and has no HTTP surface. `mail_transport.covered_envelopes` stores recipient email addresses.
5. notification-svc: user-facing queries filter by `recipient_id` (from the JWT user id), never by `org_id`, and a test asserts that a notification in org A is readable after switching to org B. An `org_id`-keyed RLS policy as in the other six services would contradict that tested behaviour (section 2.4).
6. billing-svc has no rate limiter in app code, in `requirements.txt`, or at the Caddy/nginx edge in this repo. Other Python services use slowapi (section 6).
7. The design docs disagree on whether D-02 blocks the email-worker port (section 4.3).

---

### 1. Database, role and ownership model

#### 1.1 Per-service summary

| | billing-svc | email-worker | notification-svc |
|---|---|---|---|
| Language | Python/FastAPI | Python, Kafka worker (no HTTP server) | Go/chi |
| Database | `billingdb` (`infra/postgres/init/01-create-databases.sql:28-29`) | `emaildb` (`01-create-databases.sql:15-17`) | `notificationdb` (`01-create-databases.sql:12`) |
| Role (init script) | `billing_user` (`02-create-roles.sh:76-79`) | `email_user` (`02-create-roles.sh:56-59`) | `notification_user` (`02-create-roles.sh:51-54`) |
| Password source (variable name) | `BILLING_DB_PASSWORD`, dev fallback in script (`02-create-roles.sh:27`) | `EMAIL_DB_PASSWORD` (`:23`) | `NOTIFICATION_DB_PASSWORD` (`:22`) |
| Connection variable | `BILLING_DATABASE_URL` (`app/config.py:15`) | `EMAIL_DATABASE_URL` (`app/config.py:49-52`) | `NOTIFICATION_DATABASE_URL`, required (`internal/config/config.go:41,64-66`) |
| Role named in code default | `billing` (`app/config.py:15`) | `postgres` (`app/config.py:50`), rejected in prod (`:203`) | none (no default) |
| Prod TLS guard in code | `sslmode=verify-full` required (`config.py:36-37`) | `sslmode=verify-full` required (`config.py:201-202`) | none in `config.go` (only non-empty URL) |
| Inbound internal secret | `BILLING_INTERNAL_TOKEN` (`config.py:52`), required in prod (`:38-39`) | none (no inbound API) | none (no inbound internal route) |
| Outbound internal secrets | `AUTH_INTERNAL_TOKEN` (`config.py:59`) | `AUTH_/MESSAGING_/INTEGRATIONS_INTERNAL_TOKEN` (`config.py:57,68,84`) | `AUTH_INTERNAL_TOKEN` (`config.go:54`) |
| Runs own DDL at boot as its role | yes: `db.py:54-103`, called from `main.py:25` | yes: `relay_consumer.py:1583` -> `migrations.py:16-69` | yes: `cmd/server/main.go:65` -> `internal/db/db.go:92` |
| Migrations | 10 (`services/billing-svc/migrations/`) | 5 | 7 (`internal/db/migrations/001..007`) |
| RLS policies in DDL | 0 | 0 | 0 |
| Dev compose (`docker-compose.yml`) | no `billing-svc` service at all (grep: no match) | `:164-181` | `:201-218` |
| Prod compose (`docker-compose.prod.yml`) | `:1059-1086`, 2 replicas, `TB_ENV: production` | `:845-870`, 1 container | `:900-925`, 2 replicas |
| Staging compose | `docker-compose.billing-staging.yml` (section 1.4) | none | none |

#### 1.2 Provisioning facts

- `infra/postgres/init/*` runs once on an empty data volume (`01-create-databases.sql:1-8`). For existing hosts billing uses `scripts/create-billing-db.sh`, run by `make prod-deploy` before services roll (`Makefile:717-729`; `scripts/create-billing-db.sh:10-14`). Role and DB names are parsed from `BILLING_DATABASE_URL` (`:65-82`), so the actual prod role name is whatever that URL says; `billing_user` is the init-script name only.
- Role attributes. `02-create-roles.sh` issues `CREATE ROLE ... LOGIN PASSWORD` with no explicit `SUPERUSER`/`BYPASSRLS` clause (PostgreSQL's default for `CREATE ROLE` is `NOSUPERUSER NOBYPASSRLS`). `create-billing-db.sh:141` creates it `NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION`, refuses if the role equals the bootstrap superuser (`:88-91`), and refuses to report success unless the schema owner equals the role and `rolsuper = f` (`:163-172`). It does not state `NOBYPASSRLS`.
- Ownership. Each role gets `GRANT ALL ON SCHEMA public` and `ALTER SCHEMA public OWNER TO <role>` (`02-create-roles.sh:82-91`; `create-billing-db.sh:152-160`). Because the service runs its own migrations, it owns every table. None of the three services' migrations contain `GRANT`, `CREATE ROLE`, `ALTER ROLE`, `OWNER TO`, or `BYPASSRLS` (grep; only comment hits on the word "granted"). The consequence stated by the repo itself: an owner bypasses RLS unless `FORCE ROW LEVEL SECURITY` is set (`docs/architecture/rust-target/rls_and_tenant_isolation_design.md:9-11`; `create-billing-db.sh:33-36`).
- `BYPASSRLS` / superuser: the only `NOBYPASSRLS` role in the repo is `audit_owner` (`scripts/provision-audit-roles.sql:35`). No live `rolsuper` / `rolbypassrls` result for `billing_user` / `email_user` / `notification_user` was found in any audit document. `docs/architecture/rust-target/database_architecture.md:38` asserts "No service runs as a superuser or table-owning role", citing Phase 2 §4a; the Phase 2 text I read (`forensic_audit_phase2/phase2_audit.md:70-100`) gives table/FK counts, not role attributes. Also note that sentence conflicts with the schema-ownership model above: services do own their tables.
- Prod postgres container env passes `AUTH/TASK/MESSAGING/NOTIFICATION/EMAIL/TELEMETRY/INTEGRATIONS/STICKY_DB_PASSWORD` but no `BILLING_DB_PASSWORD` (`docker-compose.prod.yml:558-565`). On a fresh volume `02-create-roles.sh:27` would therefore create `billing_user` with its script fallback; on existing hosts `create-billing-db.sh` syncs the password from the URL.
- Prod env: `x-svc-defaults` gives every app service the same `.env.prod`, which the compose header says carries every per-callee `X-Internal-Token` (`docker-compose.prod.yml:99-102,142-152,845-855`). Values not read.

#### 1.3 Statements in the repo about intent (quoted, not inferred)

- `services/billing-svc/tests/integration/conftest.py:4-6`: "billing-svc has no RLS in phase 1, so unlike task-svc there is no least-privileged-role switch".
- `services/billing-svc/app/outbox_poller.py:43-44`: "billing-svc has no RLS (see app/db.py), so unlike task-svc/sticky-svc this drain does not need a bypass-RLS step".
- `services/billing-svc/migrations/0001_billing_schema.sql:1`: "Phase 1: schema only."
- `scripts/create-billing-db.sh:33-36,152,170`: describes handing over the schema "so RLS enforces" and says "RLS would not enforce with this configuration", though billingdb defines no policy.
- No statement was found, in code or docs, that says billing-svc, email-worker or notification-svc deliberately omit RLS.

#### 1.4 Staging harness role

`docker-compose.billing-staging.yml:91-95` creates the DB with `POSTGRES_USER: ${BILLING_STAGING_POSTGRES_USER:-billing_staging}`; the image's bootstrap user is a superuser. billing-svc-staging connects with that same user (`:124,150`). A superuser bypasses RLS, so this harness (named as the verification harness in `docs/architecture/rust-target/service_migration_blueprints.md:31`) cannot exercise RLS as written. The new Rust `bliss-db` crate refuses a superuser/`BYPASSRLS` role by default (`rust-services/crates/bliss-db/src/pool.rs:85-90`, `src/config.rs:36-39,73`).

---

### 2. SQL query paths and tenant filtering

#### 2.1 Tables and tenant columns

Live column inventories (`forensic_audit_phase2/*_columns.csv`) match the migration DDL: billingdb 16 tables, emaildb 3, notificationdb 5.

| Service | Tables with `org_id` | Tenant-linked indirectly | No tenant column |
|---|---|---|---|
| billing | `billing_accounts` (PK), `credit_ledger`, `credit_purchases`, `org_billing_state` (PK), `org_membership_billing`, `billing_renewal_runs`, `membership_renewal_runs`, `org_low_balance_alert_state` (PK), `support_donations` (also `user_id`) | `credit_purchase_attempts` (`purchase_id` FK -> `credit_purchases`, `0008:17`) | `outbox` (org only inside JSON payload), `credit_packages`, `billing_pricing`, `platform_operators` (user_id only), `fx_rate_cache`, `schema_migrations` |
| email | none | none | `email_consumed` (`event_id`,`recipient_id`), `mail_transport` (`mail_id`), `schema_migrations` |
| notification | `notifications` (`001:5`), `device_tokens` (`007:11`), `outbox` (`003:15`, nullable, backfilled from payload) | none | `consumed_events` (`event_id` only), `schema_migrations` |

`email_consumed.recipient_id` is overloaded: it holds inviteId, userId, ownerUserId, recipientUserId or eventId depending on event type (`email-worker/app/worker.py:243-251`). No org value exists in emaildb to backfill from, and the service may not read other databases (`worker.py:3-4`, `migrations/0001_init.sql:3-5`).

#### 2.2 billing-svc: every SQL statement

Legend: **O** = filtered by org (and for donations also user); **I** = by id only, reached after an org-scoped check earlier in the same request; **S** = system-wide (no org predicate by design); **G** = global table, no tenant column.

End-user routes (org from JWT `org_id`, section 3):

| Location | Statement | Class |
|---|---|---|
| `routes/balance.py:41` | `SELECT ... FROM credit_ledger WHERE org_id = :org` | O |
| `routes/balance.py:35` | cursor subselect `SELECT created_at FROM credit_ledger WHERE id = :before` (client-supplied id) | **no org filter** (outer query is O) |
| `ledger.py:365,378,385` (`get_balance`, `reconcile_balance`) | `billing_accounts` / `credit_ledger` by `org_id` | O |
| `purchase_queries.py:17,51,73` | `_has_completed_purchase`, `_fetch_purchase_for_org`, `_existing_by_key` | O |
| `routes/purchases.py:113-127` | `INSERT credit_purchases` with `org_id = principal.org_id` | O (write) |
| `purchase_queries.py:44` `_fetch_purchase` | `SELECT * FROM credit_purchases WHERE id = :id` | **I** (callers `purchase_resolution.py:114,184`, `purchase_order_orchestration.py:163,221,230`) |
| `purchase_queries.py:61` `_latest_attempt` | `credit_purchase_attempts WHERE purchase_id` | **I** (callers `purchase_resolution.py:46,84`, after `:41`) |
| `routes/purchase_resolution.py:94` | `UPDATE credit_purchase_attempts ... WHERE id` | I |
| `routes/purchase_resolution.py:159` | `SELECT * FROM credit_purchases WHERE id FOR UPDATE` (after org-scoped fetch `:125`) | I |
| `purchase_settlement.py:159,208,251` | `UPDATE credit_purchases ... WHERE id` | I (row came from a locked, prior fetch) |
| `purchase_order_orchestration.py:166` | `UPDATE credit_purchases SET gateway_order_id ... WHERE id` | I |
| `purchase_attempts.py:33,50,63,112,122,136,149,165` | attempts by `purchase_id` / attempt id / `gateway_order_id` | I (no org column) |
| `routes/donations.py:94-95` | `support_donations WHERE org_id AND user_id AND idempotency_key` | O |
| `routes/donations.py:123-143` | `INSERT support_donations` with principal org/user | O (write) |
| `donation_queries.py:29-30` `_fetch_donation` | `WHERE id AND user_id AND org_id` | O |
| `routes/donations.py:176`; `donation_confirmation.py:61,76,85,92` | `UPDATE/SELECT support_donations WHERE id` | I (after `_fetch_donation`) |
| `routes/packages.py:36,53,76,118`; `routes/pricing.py:40,59,65` | `credit_packages`, `billing_pricing` | G |
| `platform_authz.py:19` | `SELECT 1 FROM platform_operators WHERE user_id` | G |
| `pricing_quote.py:48,60`; `fx.py:53,97,119`; `ledger.py:198`; `renewal.py:95`; `membership_commitment.py:48` | pricing / FX cache reads and cache write | G |

Internal routes (org from URL path, section 3; `routes/internal.py`):

| Location | Statement | Class |
|---|---|---|
| `renewal.py:115` (via `internal.py:47`) | `INSERT org_billing_state (org_id,...)` | O |
| `membership_commitment.py:68,73,78,87,105,117,144,164,181,207` | `billing_accounts`, `org_membership_billing` by `org_id` (+`user_id`) | O |
| `ledger.py:116,128,135,163,169,226,242,250,263` (via `grant_credits` / `debit_credits`) | account, ledger, low-balance state | O |

Legitimately cross-tenant paths (no tenant context exists when they start):

| Path | Statements | Why cross-tenant |
|---|---|---|
| Razorpay webhook `routes/razorpay_webhook.py:80-228` | `purchase_attempts.py:102` (`WHERE gateway_order_id`), `razorpay_webhook.py:104` (`support_donations WHERE gateway_order_id FOR UPDATE`), `:152` (`credit_purchases WHERE id FOR UPDATE`), `:161` (stores whole payload in `gateway_last_event`), `:133,:142` donation updates | Org is unknown until the order id is resolved to a row; it is then taken from the stored row (`purchase_settlement.py:166` uses `row.org_id`), never from the payload |
| Reconciliation job `reconciliation.py` (`jobs/run_reconciliation.py`) | `:102` (all pending purchases), `:123`, `:142` (all ambiguous attempts), `:208`, `:271`, `:294` | Scans all orgs by design |
| Renewal job `renewal.py` (`jobs/run_renewals.py`) | `:135` (`SELECT org_id,user_id FROM org_membership_billing WHERE status='active' AND next_renewal_at <= :now`, no org predicate), then per-membership statements filtered by `(org_id,user_id)` (`:213,246,265,275,322,341,367`) and `:159,187` | Scan is all orgs; per-row work is org-scoped |
| Outbox poller `outbox_poller.py:159,224` | `SELECT ... FROM outbox WHERE published_at IS NULL ... FOR UPDATE SKIP LOCKED`, `UPDATE outbox` | Table has no org column; background loop started in `main.py:29` |
| Order creation `purchase_order_orchestration.py:33-75,77-193`, `donations.py:52-87` | session-scoped advisory lock on a dedicated connection; 3 separate short sessions per order, each taking only `purchase_id` | Org not threaded through these functions (signatures take `purchase_id`, `amount_paise`) |

Scheduling of the jobs: renewal "not yet wired into infra/systemd" (`jobs/run_renewals.py:18-21`); reconciliation has only a staging unit (`infra/systemd/blisswork-billing-reconciliation-staging.service:2`, `scripts/run-billing-reconciliation.sh:11-18`). No prod unit for either was found. Those docs say billing-svc is "not yet" in the prod compose (`infra/systemd/README.md:370`), which is stale: it is at `docker-compose.prod.yml:1059`.

Existing tenant-isolation tests in billing: `tests/integration/test_api.py:46` (balance scoped), `:62` (ledger scoped), `tests/integration/test_purchases.py:114` (purchase lookup by other org). None for donations, retry/confirm by other org, or the `before` cursor. Test DB connects directly with no restricted role (`conftest.py:4-6`).

Lifecycle: no `org.deleted` consumer or org-purge in billing-svc or email-worker (grep: no match; contrast `services/shared/org_purge_tables` used by four other services, and notification-svc `consumer.go:324-326,1034-1059`). Billing rows for a deleted org persist.

#### 2.3 email-worker: every SQL statement

All run from Kafka consumers inside one process (`app/__main__.py:35-63`); none has an org predicate because no table has an org column.

| Location | Statement | Notes |
|---|---|---|
| `worker.py:716` (`_claim`) | `INSERT email_consumed ... ON CONFLICT (event_id, recipient_id) DO UPDATE ... RETURNING 1` | key = event/recipient ids |
| `worker.py:755` (`_mark_sent`), `:597` (notice status) | upsert `email_consumed` | |
| `relay_consumer.py:1401,1420,1454` | insert / select / update `email_consumed` | |
| `relay_consumer.py:1086,1115` | delete / touch own pending claim (`owner='relay'`) | |
| `relay_consumer.py:1518,1531` (`_reap_once`) | **sweep of all rows** `state='pending' AND owner='relay' AND consumed_at < $1`, then delete | cross-tenant by design |
| `relay_consumer.py:880,925` | read / write `mail_transport` (`covered_envelopes` = lowercased envelope email addresses, `:886,929`) | holds PII, no org column |
| `migrations.py:21-60` | `schema_migrations` | |

Where tenant separation happens instead (not in SQL): `relay_consumer.py:1281-1283` skips a message if the recipient's `orgId` returned by auth-svc differs from the event's `orgId`; `:1318` does the same for the sender. Invite / reset / verify / notice events (`worker.py:44-58`) carry no org check; they fetch secrets by `outboxId` from auth-svc (`worker.py:313-333`) and are keyed by event id. The code has a hard-coded fallback support recipient address (`worker.py:62-64`; not reproduced here).

Tests: `tests/test_task_assignment_channel_email.py:167,235` cover other-org recipient and allocator. 28 `test_*.py` files in total.

#### 2.4 notification-svc: every SQL statement

| Location | Statement | Org filter |
|---|---|---|
| `internal/httpapi/httpapi.go:185-191` | list: `WHERE recipient_id = $1 ...` (user id from JWT) | **no org filter** (by design, below) |
| `httpapi.go:383-385` | unread counts `WHERE recipient_id AND read_at IS NULL` | none |
| `httpapi.go:449-451,467` | mark one read `WHERE id AND recipient_id` | none |
| `httpapi.go:516-519` | mark all read `WHERE recipient_id` | none |
| `httpapi.go:610-625` | read-by tasks / conversation / channel / call `WHERE recipient_id ...` | none |
| `internal/push/store.go:47,52-62` | device register: delete rotated token by `(user_id, device_id)`; upsert `ON CONFLICT (token) DO UPDATE SET org_id, user_id, device_id ...` | token is globally unique, so a conflict **overwrites another user's/org's row** (`device_tokens_token_key`, `007:20`) |
| `push/store.go:72-74` | unregister `WHERE user_id AND (device_id OR token)` | by user |
| `push/store.go:85` | `TokensFor` `WHERE user_id AND is_active` (push dispatch) | by user |
| `push/store.go:103` | `DeleteToken WHERE token` (FCM-reported dead token) | none |
| `internal/consumer/consumer.go:945,966-968` | `INSERT consumed_events`; `INSERT notifications (id, org_id, ...)` with org from the Kafka event | writes org from event |
| `consumer.go:1039,1049`; `push/store.go:110` | `purgeOrg`: delete `notifications`, unpublished `outbox`, `device_tokens` `WHERE org_id = $1`, org from `org.deleted` event | org-scoped, event-driven, destructive |
| `internal/outbox/outbox.go:122-128,165,225,268,307` | publisher claims/updates `outbox` across all orgs; insert carries `org_id` | cross-tenant by design |
| `cmd/prune-event-tables/main.go` | retention delete of event tables | cross-tenant by design |
| `internal/db/db.go:143,177` | `schema_migrations` | |

By-design recipient scope: `httpapi.go:597-602` ("Recipient-owned, like markRead, so it holds after an org switch") and `internal/httpapi/read_notification_db_test.go:76-125` (`TestMarkReadAllowsRecipientOwnedNotificationAfterOrgSwitch`: a notification stored under org A is found and marked read when the caller's active org is B). The same package's `consumer/billing_test.go:109-140` asserts the opposite direction for writes: an org-A billing event creates no row under org B.

Counts: 21 `_test.go` files.

---

### 3. Endpoint classes and how org identity is derived

#### 3.1 billing-svc (24 routes; `docs/audits/phase5/api_inventory_reconciled.csv:3`)

| Route (file:line of decorator) | Auth | Org source |
|---|---|---|
| `GET /healthz` `main.py:63`; `GET /readyz` `main.py:79`; `GET /metrics` `main.py:74` | none | n/a (`/readyz` returns missing Razorpay setting names, `:88-98`) |
| `GET /api/v1/billing/balance` `balance.py:17`, `/ledger` `:25` | JWT, any member (`PrincipalDep`) | JWT `org_id` (`auth.py:100,116`) |
| `GET /balance/reconcile` `balance.py:61` | JWT + `org_admin` role claim (`auth.py:135-137`) | JWT |
| `GET /packages` `packages.py:28`, `/packages/{id}` `:44`, `GET /pricing` `pricing.py:35` | JWT, any member | none (global data) |
| `POST /packages` `:64`, `PATCH /packages/{id}` `:94`, `PUT /pricing/{key}` `pricing.py:44` | JWT + row in `platform_operators` (`platform_authz.py:14-22`), not a JWT role | none (global data) |
| `POST /purchases/quote` `purchases.py:46`, `POST /purchases` `:71`, `GET /purchases/{id}` `:171`, `POST /purchases/{id}/retry` `purchase_resolution.py:38`, `/confirm` `:120` | JWT + `org_admin` | JWT |
| `POST /donations` `donations.py:102`, `GET /donations/{id}` `donation_confirmation.py:20`, `POST .../confirm` `:29` | JWT, any member | JWT (org and user) |
| `POST /webhooks/razorpay` `razorpay_webhook.py:80` | none; HMAC-SHA256 of raw body (`razorpay.py:223-234`, constant-time, fails if secret unset) | stored row, found via order id |
| `PUT /internal/v1/billing/orgs/{org_id}/init` `internal.py:34`; `POST` `:52` and `DELETE` `:78` `/orgs/{org_id}/memberships/{user_id}` | `X-Internal-Token` (`internal.py:21-23`, constant-time and fail-closed when unset: `services/shared/internal_auth/internal_auth.py:32-42`) | **URL path** |

JWT checks (`auth.py:74-130`): EdDSA via cached JWKS, issuer checked, `sub`/`exp`/`iat` required, `sub` and `org_id` required, stale-authorization guard (`:38`, `services/shared/authz_version`). No `audience` argument is passed to `jwt.decode`. The guard uses Redis (`requirements.txt:59`) and in production the process refuses to start without `AUTHZ_REDIS_URL`/`REDIS_URL` (`authz_version.py:119-121`).

Edge exposure: `/api/billing/*` routes to `billing-svc:8010` with the prefix stripped (`infra/caddy/Caddyfile.internal:204-208,339-343`; same in `Caddyfile:227,424`). Any path containing `/internal/` and any `*/metrics`, `*/docs`, `*/openapi.json` return 404 at the edge (`Caddyfile.internal:152-157,298-302`), so `/internal/v1/billing/*` is reachable only on the compose network. `/healthz`, `/readyz` and `/webhooks/razorpay` are not blocked. Coraza WAF is in blocking mode (`infra/caddy/coraza/coraza.conf:11`).

#### 3.2 Places where org identity is not from a verified JWT

| Where | Source | Mitigation seen in code |
|---|---|---|
| billing internal routes (`internal.py:35-36,53-55,79-81`) | URL path `org_id` / `user_id` (plain `str`, no UUID validation in the app) | Shared secret only. The secret is one value per callee; the prod header says every app service receives the merged `.env.prod` (`docker-compose.prod.yml:99-102`). Caller documented as auth-svc only (`config.py:47-51`). Nothing binds the token to an org. |
| billing `/ledger` `before` (`balance.py:29-36`) | query string id used in an un-scoped subselect | outer query still `org_id = :org` |
| billing webhook body | payload fields `order_id`, `id`, `amount`, `currency` | HMAC; org never read from payload |
| billing client bodies | `razorpayOrderId` compared to stored `gateway_order_id` (`purchase_resolution.py:135`, `donation_confirmation.py:41`); signature checked against stored order id (`razorpay.py:209-220`) | yes |
| billing `Idempotency-Key` header | client-chosen | unique per `(org_id, key)` (`0007`), lookups org-scoped |
| email-worker Kafka `orgId` | event payload | cross-checked against auth-svc lookup (`relay_consumer.py:1272,1281,1318`); not used for any DB access |
| notification-svc Kafka `orgId` | event payload written into `notifications.org_id` (`consumer.go:966-968`) and used to purge (`:1039`); billing events fan out to admins resolved by auth-svc (`consumer/billing.go:87-104`, `orgadmins/client.go`) | UUID-format validation only (`consumer.go:886-895`) |
| notification-svc HTTP | user id and org id from verified claims (`jwtauth.go:101-102,122`); device body never carries identity (`devices.go:25-27`) | yes |

Kafka producer authentication/ACLs were not examined (`services/shared/kafka_security` exists; not read). Trust in Kafka-borne `orgId` rests on that layer.

#### 3.3 email-worker and notification-svc surfaces

- email-worker: no HTTP server; health is filesystem heartbeats (`docker-compose.prod.yml:856-857,862-863`). It is a client of auth-svc `/internal/users/{id}` and `/internal/outbox-events/{id}`, messaging-svc and integrations-svc `/internal/...` with per-callee tokens (`relay_consumer.py:1221-1222`, `worker.py:324-328`, `provider_mail.py:131-132`, `attachments.py:159,189`).
- notification-svc: 11 registered handlers (`httpapi.go:72-92`; the audits count 10, apparently excluding `/metrics`): `/metrics`, `/healthz`, `/readyz` unauthenticated; `/api/v1/notifications*` (6) and `/api/v1/devices` (2) behind `verifier.Middleware` (JWT + authz-version guard, `shared/jwtauth/jwtauth.go:167`). No `/internal` route. Edge: `/api/notifications/*` (`Caddyfile.internal:179-181,314-316`).

---

### 4. What the existing documents say, and what is not decided

#### 4.1 Quotations

- `docs/audits/phase5/migration_decisions_required.md:9`: billing-svc is "the only service in its peer group with no Row-Level Security migration or any other database-trigger-based integrity mechanism found".
- Same file, `:14-16`, options: "1. Confirm this is intentional ... If so, document this explicitly so a Rust port preserves the *actual* protection model rather than assuming RLS exists. 2. Treat this as a genuine gap and add the standard `apply_org_isolation()`-equivalent RLS policy ... and a rate limiter ..., either before or during the Rust port. 3. Accept the risk as-is for this specific service, with an explicit, documented sign-off, rather than silent inheritance."
- `:24`: "Option 1 first (a 30-minute conversation with whoever owns billing-svc, not more code reading) ... If the answer is 'huh, that shouldn't be the case,' Option 2 should happen **before** billing-svc is ported, not during".
- `:34-40` (D-02): "same finding ... lower severity — neither service handles payment data ... can reasonably be bundled into the same conversation as D-01".
- `docs/architecture/rust-target/rls_and_tenant_isolation_design.md:39-45`: option A "Preserve application-level filtering, verified"; B "Introduce approved RLS ... this makes RLS-enablement and Rust-cutover for these 3 services a single coordinated change, not two independent ones"; C "Accept the risk explicitly, documented ... Only with explicit owner sign-off; never as a silent default". Then: "**This document does not choose between A/B/C** ... whichever option is chosen, it must be chosen once, explicitly, before that service's Rust cutover".
- `docs/architecture/rust-target/database_migration_strategy.md:32`: the RLS enablement migration "must be sequenced with the Rust cutover of the affected service, not run independently against the still-live Python/Go version, since the old code has no concept of the session variable RLS depends on."
- `architecture_decision_records.md:90-92` (ADR-18): "Status: DEFERRED (requires OWNER-DECISION — D-01) ... explicitly not marked ACCEPTED". There is no ADR for D-02.
- `docs/architecture/rust-target/rust_architecture_risk_register.csv` RA-12: application-level tenant scoping of these three databases "was never verified by reading every query-constructing code path ... If D-01/D-02 resolve toward option A this verification becomes mandatory". Section 2 of this document is that verification for the queries as they exist today, not a sign-off.
- `docs/audits/phase5/phase5_final_migration_readiness.md:98`: "this phase did not individually open every query in these three services".
- `rls_and_tenant_isolation_design.md:30` (requirement 7): never use a superuser or table-owning role for ordinary requests. `:31` (requirement 8): background jobs must set tenant context or "run as a job explicitly authorized to use the system-internal bypass pattern".

#### 4.2 Not stated anywhere I found

Who the owner is by name; whether the omission was intentional (the only code evidence is the "phase 1" comments in 1.3); whether an upstream gateway rate-limits billing (`docker-compose.prod.yml` diff mentions a "shared nginx-proxy at 192.168.30.2", whose config is not in the repo); any RLS design for tables with no `org_id` column.

#### 4.3 Inconsistencies between the documents

| Topic | Statement A | Statement B |
|---|---|---|
| Does D-02 block email-worker's port? | `open_decisions_and_blockers.md:22`: "Implementation blocked? Yes" | `service_migration_blueprints.md:19`: D-02 "does not block the port itself"; `service_migration_sequence.csv` row 3: "does not block a behavior-preserving port" yet prerequisite "D-02 resolved OR explicit sign-off" |
| Must D-01 be resolved before billing work starts? | `open_decisions_and_blockers.md:9`: "port cannot begin until this resolves" | `service_migration_sequence.csv` row 10: "resolved before or explicitly accepted at cutover"; `rust_acceptance_criteria.csv:9`: "BEFORE this service is ported" |
| Billing Redis | catalog: "zero Redis usage of any kind" | `requirements.txt:59`, `auth.py:38`: Redis is required for the authz guard (indirect use) |
| notification-svc checked? | `MIGRATION_STATUS.md:53`: "not checked" | this document: 7 migrations, 0 policies |

#### 4.4 Owner decisions still missing (concrete)

D-01 billing-svc:
1. Was the absence of DB-level tenant isolation in `billingdb` intentional? yes / no. (Per option 1/2 split.)
2. billingdb: A (preserve and verify app-level filtering), B (add RLS), or C (accept, signed)? One answer, recorded in the gate document.
3. If A or C: accept section 2.2's pattern (org predicate on entry queries, by-id queries afterwards) as the model, or require an `org_id` predicate on the by-id statements in the Rust port too? yes / no.
4. If B, scope: (a) RLS only on the 9 `org_id` tables, or also add `org_id` to `credit_purchase_attempts` and `outbox`? (b) Is RLS enabled only at Rust cutover (per `database_migration_strategy.md:32`), accepting that the Python service cannot run against it? (c) Which cross-org paths (webhook order-id resolution, reconciliation, renewal scan, outbox poller) may use a system-scope/bypass (`bliss-db` `system-scope` feature), and which must iterate per org? (d) Must the Rust role be non-superuser/non-`BYPASSRLS` (current `bliss-db` default), which makes the staging compose need a non-superuser role? yes / no.
5. Rate limiting for Rust billing-svc: add (yes/no)? If yes: per route class (JWT routes, donations, webhook, internal), key (IP / user / org), store (Redis, fail-open like peers, or fail-closed), and numbers. Is any upstream limiter relied upon, and where is it configured?
6. Gate semantics: may Rust implementation start before the decision, with sign-off required only at cutover (CSV row 10), or must the decision precede any code (`open_decisions_and_blockers.md:9`)?
7. Is the single per-callee `X-Internal-Token` with `org_id` taken from the URL an accepted trust boundary for `/internal/v1/billing/*`? yes / no.

D-02:
8. Decide email-worker and notification-svc separately, or one answer for both?
9. emaildb: A, B or C? If B: is a schema change adding an org column to `email_consumed` / `mail_transport` approved, given historical rows have no org to backfill and some key values are not org-scoped ids? If A or C: accept that tenant separation lives in `relay_consumer.py:1281,1318` checks? yes / no.
10. notificationdb: must "recipient sees notifications from every org after an org switch" remain (yes / no)? If yes, an `org_id`-keyed policy cannot be applied to `notifications` as written; which of: recipient-keyed policy (user-id GUC), no RLS (A/C), or other?
11. `device_tokens` token upsert that rewrites `org_id`/`user_id` of an existing row (`store.go:54-61`): preserve as is? yes / no.
12. Should billingdb/emaildb get an org-deletion data policy (none exists today)? (Adjacent to D-01/D-02; not part of either as written.)

---

### 5. Rust work that is independent of the decision vs blocked

Current Rust state (`rust-services/crates`): `bliss-config`, `bliss-crypto`, `bliss-db`, `bliss-error` directories exist; no billing/email/notification crate exists. `docs/migration/rust/MIGRATION_STATUS.md:38-41` still lists `kafka-diff`, `redis-contract-check`, and 9 of 11 shared crates as not started. `bliss-db`'s migration runner already applies email-worker's 5 and billing's 10 migrations with Python-identical checksums (`postgres-suites.txt:28-29`; `crates/bliss-db/README.md:33`).

| Work item | Independent of D-01/D-02? | Basis |
|---|---|---|
| Shared crates `bliss-kafka` (manual commit, seek-back, poison DLQ), `bliss-outbox` (SKIP LOCKED claim, quarantine), `bliss-redis`, `bliss-auth`/`-authz`/`-internal-auth`, `bliss-config` | Yes | no tenant mechanism involved; email-worker and notification-svc are the intended first consumers (`service_migration_blueprints.md:19`) |
| email-worker: config + prod fail-closed validation (`config.py:187-214`), SMTP mailer, templates (~1,100 lines), attachments, provider-mail client, presence read, heartbeat health, log scrubbing, DLQ scrub allow-list, translation of the 28 test files | Yes | none touch emaildb tenant isolation |
| email-worker: `email_consumed` / `mail_transport` data-access (claim, mark-sent, reaper, transport decision) | Yes under A/C (faithful port); **blocked** under B | B adds an org column and context-setting |
| notification-svc: JWT middleware, request/response contracts (cursor pagination, unread counts), FCM client, device validation, Kafka consume/produce, outbox publisher, 21 test files | Yes | |
| notification-svc: SQL for `notifications`, `device_tokens` | Yes under A/C; **blocked** under B until Q10-Q11 answered | recipient-scoped reads vs org-keyed policy |
| billing: Razorpay client and byte-exact HMAC verification, FX and quote decimal math, purchase/donation state machines, idempotency, error envelope, JWT/authz guard behaviour, internal-token check, lazy Kafka producer, outbox poller, renewal date arithmetic (`renewal.py:61-91`), reconciliation logic, DTOs, translation of the 18 test files | Yes | no database-level isolation assumption |
| billing: data-access layer, connection role policy, migration adding policies, per-request org context, bypass for webhook/jobs, staging harness role | **Blocked** | differs by A/B/C (Q2-Q4) |
| billing: rate-limiting middleware | **Blocked** | Q5 |
| Staging-harness run of Rust billing | Blocked as a security verification; runnable as a functional parity run | harness uses a superuser (1.4) |

### 6. Rate limiting

- billing-svc today: no limiter. No `slowapi` or `Limiter` in app code or `requirements.txt`; `app/errors.py:36` only maps status 429 to an error code; `requirements.txt:59` has `redis` for the authz guard only. Only guards on request volume: a 1 MiB body cap (`middleware.py:15,24-35`), `statement_timeout` 30 s (`config.py:113`), pool 5+5 (`db.py:30-31`). Edge: no rate-limit directive in `infra/caddy/Caddyfile*` or `infra/nginx/default.conf` (grep); no rate rule in `infra/caddy/coraza/`. The Phase 4 finding BW4-01 (`docs/audits/phase4/phase4_complete_application_audit.md:70`) is confirmed.
- Other Python services: slowapi `Limiter` with Redis storage and `swallow_errors=True` (fails open), default `600/minute` per client key in task, sticky, telemetry, integrations (`task-svc/app/rate_limit.py:27-44`, `sticky-svc/app/rate_limit.py:25-39`, `telemetry-svc/app/rate_limit.py:31-43`, `integrations-svc/app/rate_limit.py:29-43`); auth-svc default `120/minute` plus a custom middleware and `authrl:` keys (`auth-svc/app/rate_limit.py:56-64`; `docs/THREAT_MODEL.md:105-107`). Key function is the proxy-aware client IP (`services/shared/client_ip`).
- messaging-svc (Go): in-process token buckets plus an optional shared Redis store (`messaging-svc/internal/middleware/ratelimit.go:1-129`, `cmd/server/main.go:464`).
- notification-svc: none (grep; only a 429 error-code mapping at `httpapi.go:799-800` and FCM 429 retry handling in `push/fcm.go`).
- email-worker: no HTTP surface; only bounded concurrency (`RELAY_MAX_CONCURRENCY` default 16, `config.py:141-144`) and a 3-failure poison threshold (`config.py:33-36`).
- Design intent for Rust: a shared `bliss-ratelimit` pattern, but "applying it to billing-svc's Rust port is explicitly gated on D-01" (`redis_architecture.md:43`).

### 7. Not found / not verified

- Live role attributes (`rolsuper`, `rolbypassrls`) and actual table owners for the three roles: not found in the repo; no database was queried.
- Values of `BILLING_DATABASE_URL`, `EMAIL_DATABASE_URL`, `NOTIFICATION_DATABASE_URL` and the dev compose role choice (set in `.env` / `.env.prod`, not read). `services/billing-svc/.env.staging.example` was not read.
- Kafka SASL/ACL configuration for `billing.events.v1`, `auth.events`, `messaging.events.v1`, `task.events.v1`.
- Whether an external proxy rate-limits billing traffic.
- Any production scheduler for billing renewals or reconciliation.
- Any named owner for D-01/D-02.


---

## Merged record: Redis usage inventory (spec input for the Rust `bliss-redis` crate)

> **Former file:** `docs/migration/rust/analysis/redis-usage.md` (last modified 2026-11-17, SHA-256 `4a2b8a4ec06b702f…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Read-only research, derived from source under `services/` and `docker-compose*.yml`. No `.env*`, `keys/`, network or docker access. Citations are `path:line` (paths relative to the repo root `Bliss-Work/`). "not found" means a grep of `services/` found nothing. Statements about slowapi/`limits`/redis-py/go-redis internals are library knowledge (no vendored copy exists locally) and are marked **[lib]**.

### 1. Which services use Redis at all

| Service | Uses Redis? | How |
|---|---|---|
| auth-svc | YES (writer + reader) | authz publisher (`authz_publish.py`), authz guard, slowapi store, sensitive-route limiter, captcha store |
| task-svc | YES | authz guard (`task-svc/app/auth.py:48`), slowapi store (`rate_limit.py:42`), `suspended_orgs()` sweeps (`deadlines.py:221`, `schedule_worker.py:252`) |
| sticky-svc | YES | authz guard (`auth.py:48`) + slowapi store (`rate_limit.py:38-39`). Nothing else |
| telemetry-svc | YES | authz guard (`auth.py:60`), slowapi store (`rate_limit.py:42`). `sessions.py` mentions Redis only in a comment |
| integrations-svc | YES | authz guard (`auth.py:50`), slowapi store (`rate_limit.py:42`) |
| billing-svc | YES (guard only) | `guard_from_env("billing-svc")` `app/auth.py:38`; no limiter (`redis==5.2.1` pinned, `requirements.txt:59`) |
| email-worker | YES | presence read (`app/presence.py`), no authz guard |
| messaging-svc (Go) | YES | authz guard via jwtauth, read cache `mc:*`, token-bucket limiter `rl:*`, `orgSuspended` for signed links |
| notification-svc (Go) | YES (guard only) | jwtauth -> authzver; `AllowAdminsWhenOrgSuspended()` (`cmd/server/main.go:74`) |
| ws-gateway / delivery-svc / outbox-redrive (Go) | YES (heaviest) | presence, replay outbox, node registry, authz guard + pub/sub subscriber |
| sticky-relay, graph-gw, region-bridge, doc-converter | NO | sticky-relay explicitly "no Redis client" (`sticky-relay/internal/emit/producer.go:4-7`); other three: no match |

Redis servers in compose: single `redis:7.4-alpine`, `--requirepass`, `--appendonly yes`, `--maxmemory 2gb --maxmemory-policy noeviction`, TLS flags commented out (`docker-compose.prod.yml:606-700`). Dev: `redis-server --appendonly yes`, no auth (`docker-compose.yml:44-47`). noeviction means a full outbox also fails presence/node/rate-limit writes (`docker-compose.prod.yml:631-682`). The actual `REDIS_URL` values come from `env_file` (not read); the compose comment says `rediss://:${REDIS_PASSWORD}@redis:6379/0` (`:611`) but TLS is not enabled on the bundled server, so the real scheme is **not found**.

### 2. Key and channel inventory

Types: S=string, Z=zset, H=hash. "Writer" is who creates it.

| Key / channel | Type | Value | TTL | Writer -> readers | Source |
|---|---|---|---|---|---|
| `authz:v:{userId}` | S | decimal ASCII int (latest `users.authz_version`) | 7200 s, refreshed on every reconcile | auth-svc -> all guards | `authz_publish.py:41,110`, `authz_version.py:58` |
| `authz:ready` | S | `str(int(db_epoch_now))`; readers test only presence | 90 s, set every ~20 s after a full pass | auth-svc -> all guards | `authz_publish.py:46,166`, `authz_version.py:61` |
| `orgsusp:{orgId}` | S | `"1"` | 600 s, refreshed every reconcile; DEL on restore | auth-svc -> all guards, task-svc sweeps, messaging signed links | `authz_publish.py:44,134`, `authz_version.py:59` |
| channel `authz:changed` | pubsub | `"{userId}:{version}"` | n/a | auth-svc -> ws-gateway | `authz_publish.py:115`, `authzver.go:43,281-291` |
| channel `orgsusp:changed` | pubsub | `"{orgId}:1"` suspended / `"{orgId}:0"` restored | n/a | auth-svc -> ws-gateway | `authz_publish.py:143-145`, `authzver.go:48,321-333` |
| `authrl:{METHOD}:{path}:{ip}` | S (int) | INCR counter | window s (60; 300 for `/auth/invites/batch`) set on first INCR | auth-svc | `auth-svc/app/rate_limit.py:224-232` |
| `captcha:{captchaId}` | H | `h`=32-byte SHA-256 raw bytes, `a`=attempt int | `CAPTCHA_TTL_SECONDS` default 300 | auth-svc | `captcha_service.py:85-87`, `config.py:176` |
| slowapi/limits buckets (key text **not found** in repo) | S counters | managed by `limits` | per window | auth-, task-, sticky-, telemetry-, integrations-svc | see section 6 |
| `presence:u:{userId}` (cluster: `presence:u:{<userId>}`) | Z | member `"{nodeId}:{connId}"`, score = epoch ms of last heartbeat (float) | 600 s; refreshed on first heartbeat and every 4th | ws-gateway -> ws-gateway, delivery-svc, email-worker | `presence.go:72,85-86,139-153` |
| `presence:o:{orgId}` (cluster: tagged) | Z | member `userId`, score epoch ms | 600 s | ws-gateway | `presence.go:73,174-176` |
| `outbox:user:{userId}` (cluster: tagged) | Z | member = raw event bytes (JSON, or 33-byte compact ref `0x01`+eventId(16)+messageId(16)), score = `occurredAt` epoch ms | 86400 s refreshed on every append; trimmed to newest 100 | ws-gateway, delivery-svc, outbox-redrive | `outbox.go:22,56,58,75-84`, `contract/compact.go:11-18,44-60` |
| `node:{nodeId}` (cluster: tagged) | S | base URL of the gateway pod | 30 s, re-SET every 10 s | ws-gateway (only if `WS_ADVERTISE_ADDR` set) -> delivery-svc, peers | `noderegistry.go:36,41,59,69`, `ws-gateway/cmd/ws-gateway/main.go:132` |
| `mc:up:{orgId}:{userId}` | S | JSON `{"u":username,"d":displayName}` | 600 s (`UserTTL`) | messaging-svc | `readcache.go:122,237`, `channels.go:938-941,979` |
| `mc:mail:{orgId}:{mailId}:{readerUserId}` | S | JSON `MailDTO` (never DRAFT) | 300 s (`MailTTL`) | messaging-svc | `readcache.go:257,264`, `mail_read.go:27-36`, `mail.go:109-127` |
| `rl:{key}` where key = `ip:{ip}`, `{name}:{ip}`, `user:{uid}:r`, `user:{uid}:w`, `preview:{uid}` | H | fields `n` (tokens, float), `ts` (Redis TIME seconds float) | 300 s | messaging-svc | `ratelimit_shared.go:45,184`, `ratelimit_http.go:14,37,59-65`, `media_preview.go:111` |

Legacy/abandoned: `presence:user:`/`presence:org:` (SET type) are intentionally dead (`store.go:156-164`); `rtc:user:*` PSUBSCRIBE and the `presence:events` channel no longer exist (`noderegistry.go:238-252`, `presence/presence.go:228-234`). No `PUBLISH`/`SUBSCRIBE` calls exist outside `authz_publish.py` (publish) and `authzver.go` (subscribe) (grep).

Key id formats: `userId`, `orgId`, `sub` are canonical lower-case hyphenated UUID strings as stored by Postgres (`str(r.id)` `authz_publish.py:102`); guard keys are built from the verified JWT `sub`/`org_id` strings verbatim (`authz_version.py:185`, `authzver.go:176`). `captchaId` = `uuid6.uuid7()` string (`auth-svc/app/service.py:53-54`). ws-gateway presence uses the PER-MEMBERSHIP user id (`m.UserID`) per org (`conn.go:208-212`, `writeloop.go:148`).

### 3. Atomic operations

Not found anywhere in `services/`: `WATCH`, `SET NX` / `SETNX`, distributed locks, `EVALSHA` by hand (redis-py `register_script` and go-redis `Script.Run` do SHA caching), `Redis Streams`, `BLPOP`/queues. All Redis writes are idempotent or best-effort.

**3.1 `_SET_IF_NEWER` (auth-svc, `authz_publish.py:51-63`)** - monotonic version write, run via `register_script`; `KEYS`=`authz:v:{u}`..., `ARGV[1]`=ttl, `ARGV[i+1]`=version:
```lua
local ttl = tonumber(ARGV[1])
for i = 1, #KEYS do
  local cur = redis.call('GET', KEYS[i])
  local v = tonumber(ARGV[i + 1])
  if (not cur) or tonumber(cur) < v then
    redis.call('SET', KEYS[i], ARGV[i + 1], 'EX', ttl)
  else
    redis.call('EXPIRE', KEYS[i], ttl)
  end
end
return #KEYS
```
Multi-key (cluster-unsafe by design; single node only). Called with all changed users at once (`authz_publish.py:109-112`).

**3.2 Captcha validate-and-consume (auth-svc, `captcha_service.py:145-168`)**, `EVAL` with 1 key `captcha:{id}`, `ARGV[1]`=submitted SHA-256 (raw bytes), `ARGV[2]`=max attempts:
```lua
local key = KEYS[1]
local stored = redis.call('HGET', key, 'h')
if not stored then return 0 end
local attempts = tonumber(redis.call('HGET', key, 'a') or '0')
if attempts >= tonumber(ARGV[2]) then
    redis.call('DEL', key)
    return 0
end
local equal = (#stored == #ARGV[1])
local diff = 0
for i = 1, 32 do
    local a = string.byte(stored, i) or 0
    local b = string.byte(ARGV[1], i) or 0
    if a ~= b then diff = 1 end
end
if equal and diff == 0 then
    redis.call('DEL', key)
    return 1
end
attempts = redis.call('HINCRBY', key, 'a', 1)
if attempts >= tonumber(ARGV[2]) then redis.call('DEL', key) end
return 0
```
Constant-time-style 32-byte compare; result `1` = success, anything else/exception = fail. Hash field `h` stores raw binary (`hset(mapping={"h": bytes, "a": 0})` `captcha_service.py:86`); client is NOT `decode_responses` so replies are `bytes` (`:100`).

**3.3 `removeOrgPresenceIfEmptyScript` (ws-gateway, `store/presence.go:201-207`)**, `KEYS[1]`=`presence:u:{user}`, `KEYS[2]`=`presence:o:{org}`, `ARGV[1]`=stale cutoff (float string `%f`), `ARGV[2]`=userId:
```lua
redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', '(' .. ARGV[1])
if redis.call('ZCARD', KEYS[1]) > 0 then
  return 0
end
return redis.call('ZREM', KEYS[2], ARGV[2])
```
Cluster mode replaces it with a non-atomic reap/ZCARD/ZREM/re-check sequence (`presence.go:235-267`) because the two keys are in different slots.

**3.4 `tokenBucket` (messaging-svc, `ratelimit_shared.go:61-93`)**, 1 key `rl:{key}`, ARGV=`rate/sec (perMin/60.0)`, `burst (perMin)`, `ttl 300`; returns 1 allowed / 0 denied (comments removed here):
```lua
local key   = KEYS[1]
local rate  = tonumber(ARGV[1])
local burst = tonumber(ARGV[2])
local ttl   = tonumber(ARGV[3])
local t   = redis.call('TIME')
local now = tonumber(t[1]) + tonumber(t[2]) / 1000000
local state  = redis.call('HMGET', key, 'n', 'ts')
local tokens = tonumber(state[1])
local ts     = tonumber(state[2])
if tokens == nil or ts == nil then tokens = burst; ts = now end
local elapsed = now - ts
if elapsed < 0 then elapsed = 0 end
tokens = math.min(burst, tokens + elapsed * rate)
local allowed = 0
if tokens >= 1 then tokens = tokens - 1; allowed = 1 end
redis.call('HSET', key, 'n', tokens, 'ts', now)
redis.call('EXPIRE', key, ttl)
return allowed
```
Uses `redis.call('TIME')` (non-deterministic script; needs Redis >= 5 / effects replication - Redis 7.4 in prod).

**3.5 MULTI/EXEC (go-redis `TxPipeline`)** - ws-gateway only:
- `AddPresence`: `ZADD presence:u:{u} <nowMs> "{node}:{conn}"` + `EXPIRE 600s` (`presence.go:84-87`).
- `AddOrgPresence`: `ZREMRANGEBYSCORE presence:o:{o} -inf (<cutoff>` + `ZADD presence:o:{o} <nowMs> <user>` + `EXPIRE 600s`; `becameOnline = ZADD added>0` (`presence.go:173-183`). Cutoff formatted `"(%f"`.
- `OnlineUserIDs`: `ZREMRANGEBYSCORE ... -inf (<cutoff>` then `ZRANGEBYSCORE <cutoff> +inf` (`presence.go:279-286`).
- `AppendOutbox` (single user): `ZADD` + `ZREMRANGEBYRANK key 0 -101` + `EXPIRE 86400s` (`outbox.go:78-82`).
Non-transactional pipelines: `TouchPresence` (2 ZADD, plus 2 EXPIRE when `beat%4==1`, `presence.go:111-123,151-153`), `AppendOutboxMulti` (3 cmds/user, same as above, `outbox.go:103-115`), `NodesForUsers` (`ZRANGEBYSCORE presence:u:{u} <cutoff> +inf` per user, `noderegistry.go:100-108`), `OnlineAmong` (same with `LIMIT 0 1`, `presence.go:318-328`), `fetchNodeAddrs` (pipelined GET, not MGET, `noderegistry.go:216-220`), auth-svc `publish`/`sync_org_suspensions` (`pipeline(transaction=False)`, `authz_publish.py:113,132,140`).

**3.6 INCR+EXPIRE (auth-svc `SensitiveRateLimitMiddleware`, `rate_limit.py:224-236`)** - NOT atomic: `INCR k`; if result==1 `EXPIRE k window`; else `TTL k`, and if `ttl<0` `EXPIRE k window`. Allowed iff `count <= limit`. A crash between INCR and EXPIRE leaves a TTL-less key until the next request re-arms it (handled by the `ttl<0` branch).

**3.7 Other single commands**: `MGET` (guard), `EXISTS` (Go `OrgSuspended`), `GET orgsusp:{o}` (Py `org_suspended`), `SCAN MATCH orgsusp:* COUNT 500` (`authz_version.py:226`, `authz_publish.py:137`), `SET orgsusp:{o} 1 EX 600` pipelined (`authz_publish.py:134`), `SET authz:ready ... EX 90` (`:166`), `DEL orgsusp:{o}` (`:142`), `SET node:{id} addr EX 30` / `DEL` (`noderegistry.go:69,79`), `ZREM presence:u:{u} node:conn` (`presence.go:158`), `ZSCORE presence:o:{o} user` (`:360`), `ZRANGE outbox -100 -1`, `ZREVRANGEBYSCORE outbox <cursor> +inf LIMIT 0 100`, `ZRANGE outbox 0 0 WITHSCORES` (`outbox.go:233-248`), `ZCOUNT presence:u:{u} <cutoff> +inf` (email-worker `presence.py:49`), captcha `HSET`/`EXPIRE`/`HGETALL`/`HINCRBY`/`DEL` (`captcha_service.py:86-87,97,117,134`), messaging `GET`/`SET ... EX`/`DEL`.

### 4. Pub/Sub and invalidation flows

- `authz:changed`: PUBLISH only in `AuthzPublisher.publish` after the Lua write, one `PUBLISH` per changed user in a non-transactional pipeline (`authz_publish.py:113-116`). Subscribers: ws-gateway `verifier.Guard().Watch` -> `h.CloseUserBelow(userID, version)` (`ws-gateway/cmd/ws-gateway/main.go:237-243`). Payload parse = split at LAST `:`; version must parse as int >= 1 (`authzver.go:281-291`). Subscribe is a latency optimisation: the ping tick re-runs `CheckAuthz` (`writeloop.go:95`), so a missed message costs one tick. go-redis re-subscribes on reconnect (`authzver.go:244-246`).
- `orgsusp:changed`: PUBLISH `"{orgId}:1"` for newly suspended orgs and `"{orgId}:0"` for cleared flags (`authz_publish.py:141-146`). ws-gateway `WatchOrgs` acts only on suspended=true (`CloseOrg`) (`main.go:250-257`). Payload must be `"<id>:0|1"` with exactly one trailing digit (`authzver.go:321-333`).
- Python services never subscribe (grep: no `pubsub`/`subscribe` in `*.py` except Kafka consumers).
- Read-cache invalidation (messaging-svc): `DEL mc:up:{org}:{user}` AFTER the Postgres commit when the auth-svc user event is consumed (`store/outbox_projection.go:42`); `DEL mc:mail:...` after `MarkMailRead` commit (`mail_read.go:345`). The TTLs (600 s / 300 s) are the backstop for a lost DEL (`readcache.go:113-122,259-264,312-323`).
- authz publication is also write-through: `AuthzPublishMiddleware` publishes before any successful non-GET/HEAD/OPTIONS response leaves auth-svc, else responds 503 `AUTHZ_PROPAGATION_PENDING` with `Retry-After: 5` (`authz_publish.py:199-225`). Reconcile loop every 20 s republishes users with `authz_changed_at` in the last 900 s, then `sync_org_suspensions`, then refreshes the sentinel (`:160-168`, `:47-49`, `:170-180`). Billing paths `/v1/integrations/aeiv/`, `/auth/billing/` also trigger an immediate `sync_org_suspensions` (`:71,208-209`).

### 5. Presence semantics (ws-gateway; read by email-worker)

- Two zsets scored by last-heartbeat epoch ms. Stale cutoff `presenceStaleAfter = 120 s`, heartbeat `PresenceHeartbeatInterval = 45 s`, key TTL 600 s, TTL re-armed on beats 1,5,9... (`beat%4==1`) (`presence.go:54,64,69,139,151-153`). Reads reap before answering (`ZREMRANGEBYSCORE -inf (cutoff`).
- Connect: for each membership `ZADD presence:u:{m.UserID} now "{nodeId}:{connId}"`, `AddOrgPresence`; `presence.online` is announced only when `ZADD` added a new org member (`conn.go:207-224`, `presence.go:170-184`). Failures are logged and tolerated (8 s timeout, `conn.go:226-228`).
- Heartbeat: `TouchPresence` for every membership every 45 s; failure only logged (`writeloop.go:128-152`).
- Disconnect: `ZREM presence:u:{u} "{node}:{conn}"` then, after `WS_PRESENCE_OFFLINE_GRACE_MS` (default 5000, `config.go:240`), `RemoveOrgPresenceIfLast` (script 3.3) decides `presence.offline` (`conn.go:175-179`, `shutdown.go:14-34`). No startup sweep and no global delete (`main.go:73-85`).
- Online queries: `/presence` -> `OnlineUserIDs` (org zset), `POST /presence/query` -> `OnlineAmong` (<= 500 ids, per-user zsets, `ZRANGEBYSCORE ... LIMIT 0 1`) (`presence_http.go:22-40,59-100`). RTC peer check -> `IsOnlineInOrg` = `ZSCORE presence:o:{org} user >= cutoff` (`presence.go:358-367`), cached in-process by the dispatcher (`signal/dispatcher.go:145-165`).
- email-worker online test: `ZCOUNT presence:u:{recipient} (now_ms - 70000) +inf > 0`; ANY exception returns online=True (skip email, fail-open) (`presence.py:33,42-57`). It uses a 70 s window while ws-gateway uses 120 s (see hazards). The key it reads has NO hash tag, so it only works against a non-cluster keyspace.
- Fan-out routing: `NodesForUsers` reads `presence:u:{u}` members (`nodeId` = text before first `:`), `NodeAddrs` resolves `node:{id}` with a 10 s in-process cache (`nodeAddrCacheTTL = nodeTTL/3`), misses not cached (`noderegistry.go:44-55,93-146,173-202`).
- Replay outbox: `Replay(lastSeenSeq<=0)` = `ZRANGE -100 -1`; else `ZREVRANGEBYSCORE min=<seq> (INCLUSIVE) max=+inf LIMIT 0 100`, reversed to oldest-first, `truncated = oldest_score > lastSeenSeq` (`outbox.go:227-263`). Score = `contract.EpochMs(occurredAt)` (RFC3339Nano -> UTC ms; missing/invalid -> now) (`contract/score.go:13-22`). Member = `DeliveryPayload(raw)` (drops top-level `members` key; re-marshalled via `map[string]json.RawMessage`, i.e. keys sorted, only if `members` present, `payload.go:51-76`) or the compact ref for `message.created` with parseable UUIDs (`compact.go:36-60`).

### 6. Rate limiting and captcha

- **Python slowapi (auth/task/sticky/telemetry/integrations)**: `Limiter(key_func=rate_limit_key, default_limits=[...], headers_enabled=True, storage_uri=SLOWAPI_STORAGE_URI or REDIS_URL or "memory://", swallow_errors=True)`. Default limits: auth `120/minute` (`auth-svc/app/rate_limit.py:56`), task/telemetry/integrations/sticky `600/minute`. Per-route `@limiter.limit`: task-svc `60/minute` x2 and `15/minute`; telemetry-svc `10/minute`, `60/minute` (greps above). Identity key = `user:{principal.user_id}` if the verified principal is set, else `ip:{client_ip}` where client_ip is the `trusted_proxy_hops`-th entry from the RIGHT of `X-Forwarded-For`, else the peer (`shared/client_ip/client_ip.py:54-89`). 429 body `{"error":{"code":"rate_limited","message":"too many requests","requestId":rid}}` with fixed `Retry-After: 60` (`sticky-svc/app/rate_limit.py:43-55`). Redis key names/algorithm are internal to `limits` (strategy not set in repo so the library default applies): **[lib]** keys look like `LIMITER/{key}/{scope}/{amount}/{multiple}/{granularity}`, fixed-window INCR+EXPIRE; whether the default-limit scope is the endpoint (per-route budgets) or global is NOT determinable from the repo (repo comments call it a "global per-key safety net", `sticky-svc/app/rate_limit.py:25`). Treat as unverified.
- **auth-svc sensitive routes** (`authrl:*`, section 2/3.6): table `_SENSITIVE_LIMITS` `(METHOD,path)->(max, window s)` at `rate_limit.py:93-168` (e.g. login 10/60, super-admin login 5/60, forgot 3/60, invites batch 5/300, captcha `captcha_rate_limit_per_minute`=20 `config.py:185`). Per-IP only (`client_ip`), Redis down -> falls back to in-process dict (per pod), never denies (`:237-239`).
- **Captcha** (`captcha:{id}`): put = `HSET {h,a=0}` then `EXPIRE ttl` (two commands, not atomic, `:86-87`). `get` = `HGETALL`; `validate_and_consume` = Lua 3.2. On Redis error: `put` degrades to the in-process dict; `get`/`validate`/`bump_attempts` FAIL CLOSED (returns None / False / max_attempts) (`:93-137,178-180`). `captcha_max_attempts`=5, ttl=300 (`config.py:176-180`).
- **messaging-svc** token buckets: defaults `IPPerMinute=300`, `UserReadsPerMin=600`, `UserWritesPerMin=120` (`ratelimit.go:43-47`); key list in section 2. Any Redis failure/timeout (100 ms) returns `ok=false` and falls back to the in-process bucket - never a denial (`ratelimit_shared.go:171-190`, `ratelimit.go:136-152`). Shared path does NOT also debit the local bucket.

### 7. authz version and org-suspension semantics

Decision (identical in Python `authz_version.py:164-201`, Go `authzver.go:154-201`):
1. any role == `super_admin` -> allow, no Redis.
2. guard disabled (no URL, non-prod) -> allow.
3. `av` claim not an int >= 1 (bool rejected in Py) or `sub` empty -> `StaleAuthorization` 401 `stale_authorization` (Py: `av` check first, then empty `sub`; Go: both in one test).
4. `strict = role contains "org_admin" OR method not in {GET,HEAD,OPTIONS}` (method default POST in Py).
5. fail-fast window: if now < `down_until` treat as Redis-unreachable.
6. one `MGET authz:ready authz:v:{sub} orgsusp:{org_id or "-"}` (3 keys, same call).
7. error (or len != 3) -> set `down_until = now + 1 s`, then degraded.
8. sentinel nil -> degraded (reason `sentinel_missing`).
9. `authz:v` present: parse int (failure -> degraded `corrupt_version`); `av < current` -> 401 `stale_authorization`. Absent key means "unchanged".
10. `orgsusp` present and not (`allow_admins` and role `org_admin`) -> 403 `organization_suspended`. (Flag only honoured after the sentinel check passed, i.e. never trusted alone.)
11. degraded(strict): strict -> 503 `authorization_unavailable` (FAIL CLOSED, metric `fail_closed_{reason}`); non-strict (member GET/HEAD/OPTIONS) -> allow, metric `degraded_allow_{reason}`.
`allow_admins` is set only by auth-svc (`auth_dep.py:55`) and notification-svc (`jwtauth.go:68-71`); sticky-svc uses default False.
Side helpers (no JWT): `org_suspended(org)` GET/EXISTS, FAILS OPEN, metric `org_flag_unavailable` (Py `:203-214`, Go `:207-217`); `suspended_orgs()` = SCAN `orgsusp:*` COUNT 500, FAILS OPEN to `[]` (`:216-229`), used by task-svc deadline/schedule sweeps; messaging-svc uses `Guard().OrgSuspended` to refuse signed-link routes (`api.go:109`, `org_suspension.go:13-21`). Metric `authz_check_total{service,result}` results: `ok`, `stale`, `missing_av`, `org_suspended`, `fail_closed_*`, `degraded_allow_*`, `org_flag_unavailable`; Prometheus alerts match `fail_closed_.*` / `degraded_allow_.*` (`infra/observability/prometheus/rules/authorization.yml:37-49`).
Service labels: Python `guard_from_env("<svc>")` (`sticky-svc`, `task-svc`, ...); Go jwtauth uses the fixed label `go-http` (`jwtauth.go:58`), ws-gateway `ws-gateway` (`auth.go:75`).

### 8. Connection configuration

| Client | URL env | TLS | Auth | Timeouts / pool / retry | Source |
|---|---|---|---|---|---|
| Py authz guard (all Py services) | `AUTHZ_REDIS_URL` else `REDIS_URL`; unset in prod -> `RuntimeError` at import; unset in dev -> guard disabled | from URL scheme (`rediss://`), no CA option | in URL | `socket_timeout=0.25`, `socket_connect_timeout=0.25`, `health_check_interval=15`, `decode_responses=True`; no retry/pool args (redis-py defaults **[lib]**) | `authz_version.py:101-132` |
| Py authz publisher (auth-svc) | same | same | in URL | `socket_timeout=1.0`, `socket_connect_timeout=1.0`, `health_check_interval=15`, `decode_responses=True`; prod requires URL | `authz_publish.py:183-193` |
| Py slowapi (all 5) | `SLOWAPI_STORAGE_URI` or `REDIS_URL` (pydantic fields `slowapi_storage_uri`, `redis_url`) else `memory://` | URL scheme | in URL | slowapi/`limits` defaults; `swallow_errors=True` | e.g. `sticky-svc/app/rate_limit.py:38-39`, `config.py:48-49` |
| auth-svc sensitive limiter | `settings.redis_url or slowapi_storage_uri`, only if starts `redis://`/`rediss://` | scheme | in URL | `socket_timeout=0.25`, `socket_connect_timeout=0.25` (no decode) | `rate_limit.py:186-198` |
| auth-svc captcha | same URL rule | scheme | in URL | `socket_timeout=0.5`, `socket_connect_timeout=0.5` (no decode) | `captcha_service.py:72-80` |
| email-worker | `REDIS_URL`, default `redis://redis:6379/0` | scheme | in URL | NONE set: `Redis.from_url(url, decode_responses=True)` (library defaults, i.e. no socket timeout **[lib]**) | `config.py:103-106`, `presence.py:40` |
| Go authzver | `AUTHZ_REDIS_URL` else `REDIS_URL`; prod unset -> error | `redis.ParseURL` (scheme) | in URL | `DialTimeout=ReadTimeout=250ms`, `MaxRetries=0`; WriteTimeout/pool = go-redis defaults **[lib]**; fail-fast 1 s | `authzver.go:110-128` |
| ws-gateway/delivery-svc/outbox-redrive store | `REDIS_URL`, default `redis://redis:6379/0`; comma list => `ClusterClient` | `rediss://` via `ParseURL`; `REDIS_CA_CERT` (PEM path -> RootCAs), `REDIS_TLS_SKIP_VERIFY=1` (test only); cluster takes first URL's user/pass/TLS | in URL | NO client timeouts/pool/retry set (go-redis defaults **[lib]**, numbers not verified here); per-call ctx timeouts 3-8 s in callers (e.g. `conn.go:228`, `writeloop.go` ping timeout, `shutdown.go:16`); `Ping` at startup 5 s warn-only; `/readyz` Ping 3 s | `store/store.go:49-109`, `config.go:225`, `main.go:59-70`, `health.go:30-40` |
| messaging readcache | `REDIS_URL` (optional; empty -> nil cache that always misses) | `ParseURL` | in URL | Dial/Read/Write 50 ms, `PoolSize=150`; cluster supported | `readcache.go:82-181` |
| messaging rate store | `REDIS_URL` (optional) | `ParseURL` | in URL | Dial/Read/Write 100 ms, default pool | `ratelimit_shared.go:38-142` |

Cluster mode (comma-separated URLs) exists only in ws-gateway store, messaging readcache and rate store; only ws-gateway changes key names (hash tag `{id}`) (`store.go:165-188`). Messaging keys are untagged and single-key (`readcache.go:223-225`). Python and authzver clients are single-node only.
Startup posture: messaging-svc bad URL = exit 1, unreachable = warn (`main.go:130-180`); ws-gateway `store.New` error = exit, ping failure = warn (`main.go:59-70`); sticky-svc `/readyz` checks Postgres only (`main.go:141-157`) - Redis is not in readiness; ws-gateway `/readyz` is Redis ping only.

### 9. Failure behaviour per use

| Use | On Redis error/timeout | Fail mode |
|---|---|---|
| JWT authz guard, privileged or unsafe method | 503 `authorization_unavailable` | CLOSED |
| JWT authz guard, member GET/HEAD/OPTIONS | allowed, `degraded_allow_*` | open (bounded by 300 s token life) |
| Guard `org_suspended`, `suspended_orgs` | false / `[]` | OPEN |
| auth-svc authz publish (mutating request) | 503 `AUTHZ_PROPAGATION_PENDING` (change already committed) | CLOSED to caller |
| auth-svc reconcile loop | logged, retried in 20 s; sentinel not refreshed (-> readers go degraded after <= 90 s) | n/a |
| slowapi limiter | `swallow_errors=True`, request served | OPEN |
| auth-svc `authrl:*` | in-process fallback | degrade (per pod) |
| captcha `put` | in-process dict | degrade |
| captcha get/validate/bump | not found / false / exhausted | CLOSED |
| messaging token bucket | in-process bucket | degrade |
| messaging read cache | miss (all errors incl. unparsable JSON); `Set`/`Del` best-effort | miss, never errors |
| ws-gateway presence write/heartbeat | logged; user may appear offline after 120 s | log + continue |
| ws-gateway `Replay` | hello fails: `replay.failed` frame (retryable=true) to clients that advertise the capability; legacy clients get no frame (`replay.go:114-131`, `hello.go:88-103`); no partial replay | CLOSED (no events delivered) |
| ws-gateway outbox write (Kafka consumers) | retried with jittered backoff (inline write 20-200 ms policy, 5 s per attempt; consumer/router paths 100 ms..5 s); event parked to a Kafka topic only for repeated "rejected" replies (WRONGTYPE / generic `ERR`, not OOM/max-clients) or after `WS_FANOUT_PARK_AFTER_S` while Redis serves other writes; offset commit waits for durability | durable-or-retry |
| email-worker presence | returns online=True (skip email) | OPEN (suppresses mail) |

Sources: `authz_version.py:181-235`, `authzver.go:176-226`, `authz_publish.py:199-225`, `rate_limit.py:237-239`, `captcha_service.py:89-137`, `ratelimit_shared.go:177-189`, `readcache.go:65-69,277-331`, `writeloop.go:122-152`, `hello.go:88-103`, `durable/classify.go:43-66`, `router/consumer.go:36-64`, `fanout/fanout.go:80-134`, `presence.py:51-57`.

### 10. sticky-svc: exactly what it needs from Redis

Files that touch Redis in `services/sticky-svc`: only `app/auth.py` (guard), `app/rate_limit.py` (slowapi), `app/config.py` (two URL fields), `requirements.txt` (`redis==5.2.1`, `slowapi==0.1.9`, `../shared/authz_version`), `Dockerfile:45` (copies `shared/authz_version`). `consumer.py`, `outbox.py`, `jobs/`, `routes/` have no Redis code (grep); Kafka+Postgres only. No pub/sub, no Lua, no writes by sticky-svc to any Redis key other than whatever `limits` writes.

1. **Authz guard** (`auth.py:48`): `guard_from_env("sticky-svc")` at import, default `allow_admins=False`. In `verify_bearer` after JWT signature/claims succeed (requires `sub` and `org_id`, `auth.py:125-128`) it calls `_authz_guard.check(claims, method)` (`auth.py:130-134`); `AuthzError` -> HTTP `exc.status_code` with `detail=exc.code` (401 `stale_authorization`, 403 `organization_suspended`, 503 `authorization_unavailable`). One `MGET` of 3 keys per authed request. `org_suspended()` / `suspended_orgs()` are NOT used by sticky-svc.
2. **Call frequency**: `PrincipalMiddleware` calls `verify_bearer` for every request carrying a Bearer token, before slowapi (effective order CORS > body-size > security-headers > request-id > Principal > SlowAPI, `main.py:95-102`); the result is cached on `request.state` so a verified token costs one MGET (`middleware.py:110-127`, `auth.py:160-163`). A request the middleware rejected is re-verified in `require_principal` (second MGET on authz-rejected paths).
3. **Rate limiter** (`rate_limit.py:23-40`): `Limiter(key_func, default_limits=["600/minute"], headers_enabled=True, storage_uri=SLOWAPI_STORAGE_URI or REDIS_URL or "memory://", swallow_errors=True)`; no `@limiter.limit` decorators in sticky routes (grep). `SlowAPIMiddleware` + `app.state.limiter` + `RateLimitExceeded` handler (`main.py:91-95`). Bucket key `user:{user_id}` / `ip:{client_ip}` with `TRUSTED_PROXY_HOPS` default 1 (`config.py:34`). Responses carry `X-RateLimit-*` headers (headers_enabled) and a 429 envelope with `Retry-After: 60`.
4. **Env**: `REDIS_URL`, `SLOWAPI_STORAGE_URI`, `AUTHZ_REDIS_URL`, `TB_ENV`, `TRUSTED_PROXY_HOPS`. Prod validator does NOT require REDIS_URL (`config.py:63-79`), but the guard raises at import in production without `AUTHZ_REDIS_URL`/`REDIS_URL` (`authz_version.py:119-121`). Tests use a real Redis at `AUTHZ_TEST_REDIS_URL` (default `redis://127.0.0.1:55445/0`) and assert: stale -> 401 for all methods, missing `av` -> 401, flushed Redis -> admin GET 503 / member POST 503 / member GET allowed, dead Redis -> admin 503 (`sticky-svc/tests/test_authz_guard.py:47-87`).

### Minimal bliss-redis requirements for sticky-svc

Only what the code above actually exercises:

1. **Client**: async, single-node, URL-configured (`redis://` and `rediss://` with user/password/db from URL); resolve URL as `AUTHZ_REDIS_URL` else `REDIS_URL` for the guard; `SLOWAPI_STORAGE_URI` else `REDIS_URL` else in-memory for the limiter. Guard options to replicate: connect timeout 250 ms, command/read timeout 250 ms, health check 15 s, no retries, string values. Cluster, pub/sub, scripts, pipelines, hash/zset commands are NOT needed.
2. **Commands**: `MGET` (3 keys: `authz:ready`, `authz:v:{sub}`, `orgsusp:{org_id}`) returning `Option<String>` x3. That is the entire guard surface for sticky-svc. (If the Rust port keeps shared helpers: `GET`/`EXISTS orgsusp:{org}` and `SCAN MATCH orgsusp:* COUNT 500` exist in the shared module but sticky does not call them.)
3. **Guard logic** (section 7): super_admin bypass; disabled-when-unset (non-prod only) and hard error at startup in prod when no URL; `av` validation; strict = `org_admin` role or non-safe method; fail-fast window 1 s after any error; sentinel-missing/corrupt-version/unreachable -> degraded(strict ? 503 : allow); stale -> 401; org flag -> 403 (allow_admins=false); outcome counter `authz_check_total{service="sticky-svc",result}` with the exact result strings so the existing alerts keep matching.
4. **Rate limiter**: a per-key (`user:{uuid}` / `ip:{addr}`) 600 requests/minute budget shared across replicas (compose runs 2 sticky replicas per `rate_limit.py:28-32`), fail-open on any Redis error (log, never 500), 429 JSON envelope + `Retry-After: 60`, `X-RateLimit-Limit/Remaining/Reset` headers, XFF-from-right client-IP derivation with `TRUSTED_PROXY_HOPS=1`. Primitive needed: fixed-window `INCR`+`EXPIRE` (or one Lua/`SET EX`-based equivalent). Using slowapi-compatible key text is only necessary if Python and Rust replicas must share a bucket during a rolling cutover (see hazards). Falls back to in-process counters when no URL is configured.
5. **No other Redis access** in sticky-svc: no writes of authz keys, no publish/subscribe, no readiness dependency on Redis.

### Compatibility hazards (must not change)

1. **Key text is the contract**: `authz:v:{sub}`, `authz:ready`, `orgsusp:{org_id}` (literal `-` when org id absent), `authz:changed`, `orgsusp:changed`; id strings used verbatim from the JWT claim (no case-folding, no UUID re-formatting). Payloads `"{id}:{version}"` / `"{id}:{0|1}"` are parsed from the LAST colon.
2. **Value formats**: version is a decimal ASCII integer string written by `SET ... EX` inside Lua (a Rust reader must `parse::<i64>` the string; non-numeric = degraded `corrupt_version`, not "stale"); sentinel is any non-nil string; `orgsusp` value `"1"` but only existence matters; `av` JSON claim must be an integer >= 1 (floats like `2.0`: Go accepts integral float64; Python rejects non-int, `authz_version.py:171`; Go `jwtauth.go:116-121`) - decide deliberately.
3. **Fail posture is asymmetric and relied on by alerts**: strict -> 503 closed; member read -> open; org-flag helpers -> open; limiter -> open; captcha -> closed; email-worker presence -> open. Flipping any changes security or availability behaviour. Metric result label strings are matched by `fail_closed_.*` / `degraded_allow_.*` alert regexes.
4. **Sentinel semantics**: absent `orgsusp`/`authz:v` is trusted ONLY while `authz:ready` exists; the flag and version are never honoured without the sentinel being read in the same MGET.
5. **Divergence to resolve between the Python and Go guards**: the Python fail-fast branch raises inside the `try` and the `except` re-arms `_down_until = now + 1 s` on every rejected call (`authz_version.py:182-189`), so under continuous traffic (>= 1 req/s) the window is extended indefinitely and Redis is not re-probed; the Go guard returns early without re-arming (`authzver.go:169-171`), so it re-probes after 1 s. Pick Go's behaviour deliberately. Python also checks `av` before `sub`; Go folds both into one 401.
6. **Timeouts**: guard 250 ms is a latency SLO on every authed request; Rust must not use a longer default or enable retries (Go sets `MaxRetries=0`). email-worker and ws-gateway store currently set no timeouts (library defaults); do not copy that unintentionally.
7. **Rate-limit keys are NOT portable**: slowapi/`limits` key text and algorithm are library internals (not in repo). A Rust limiter on a different key scheme does not share budgets with still-running Python replicas (effective limit doubles during a mixed rollout). Budget semantics (600/min per `user:`/`ip:` key; per-route vs global scope unresolved, see section 6) should be pinned by a decision, not inherited by accident.
8. **Serialization details elsewhere (for later crates)**: presence cutoffs are formatted with `%f` and compared as zset scores (`(`-exclusive on reap, inclusive on read); outbox score is epoch ms as float64 (exact below 2^53); outbox member is the exact byte string (idempotent ZADD depends on byte-identical payloads, so re-marshalling field order matters; compact ref is binary, first byte `0x01`, 33 bytes); captcha `h` is raw 32 bytes (not hex) and read replies are bytes; messaging cache JSON uses field names `u`/`d` and the `MailDTO` json tags; `rl:*` hash fields `n`/`ts` are floats.
9. **Cluster key naming**: ws-gateway tags keys with `{id}` ONLY in cluster mode; single-node keys are untagged and must stay that way (`store.go:173-182`). email-worker reads `presence:u:{id}` untagged and would not see a cluster keyspace.
10. **Staleness windows are mismatched**: ws-gateway stale-after is 120 s (`presence.go:64`) while email-worker uses 70 s and its docstring says it mirrors ws-gateway (`presence.py:19,32-33`). Also `docker-compose.prod.yml:644-646` comments describe a 7-day outbox TTL and a 2000 cap, but the code is 24 h and 100 (`outbox.go:22,56`); code is authoritative.
11. **noeviction + 2 GiB**: every key class shares one keyspace; a full outbox makes authz/rate-limit/presence writes fail (`docker-compose.prod.yml:631-662`). `bliss-redis` must surface write errors (do not swallow OOM as success).
12. **Lua is multi-key only on single node**: `_SET_IF_NEWER` and the presence script cannot run on a cluster as written; do not "improve" them to cluster-tagged keys without a migration plan.

### Not found / unverified

- No `WATCH`, `SET NX`, locks, streams, `BLPOP`, `EVALSHA` in `services/`.
- Real `REDIS_URL` / `AUTHZ_REDIS_URL` / `SLOWAPI_STORAGE_URI` values and scheme in prod: in env files that were not read.
- slowapi 0.1.9 / `limits` key format, default strategy and default-limit scope: library internals, no vendored source locally.
- go-redis v9.7.3 / redis-py 5.2.x default timeouts, pool size and retry counts: library defaults, not in repo.
- notification-svc, messaging-svc, and other Go services' Redis use beyond the shared `authzver` guard (notification-svc has no other Redis code).


---

## Merged record: Cross-service contract audit (source level)

> **Former file:** `docs/migration/rust/CROSS_SERVICE_CONTRACT_AUDIT.md` (last modified 2026-11-25, SHA-256 `71ca73b40cf27e6e…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

STATUS: derived by reading legacy and Rust SOURCE in the working copy. Nothing was compiled, executed or observed on a running system. "Matches" below means "intended to match, per the cited source"; none of it is parity-validated.
Last updated 2026-11-23. Legend: OK = Rust source reproduces the legacy contract; GAP = known difference; OPEN = needs an owner decision or a dev-host check.

### 1. Authentication tokens and claims

| Contract | Producer (legacy / Rust) | Verifiers | State |
|---|---|---|---|
| Access JWT: EdDSA, header `alg,kid,typ`; claims `sub, org_id, roles, username, plan, jti, iss, iat, exp` + optional `memberships` (<=24 of `{o,u}`), `sid`, `av` (integer); TTL 300 s; no `aud` | auth-svc `keys.rs` (round-trip unit test through `bliss_auth::jwt::decode`) | every service through `bliss-auth` (`verify_bearer[_with_claims]`) | OK in source. `bliss-auth` refuses any truthy `aud`; JWT `aud` policy still OPEN (owner-decisions register: needs the legacy verifier check). `av` is always an integer so D-07 (float `2.0`) does not arise at mint. |
| JWKS: current key plus previous key during rotation (`JWT_PUBLIC_KEY_PATH_PREVIOUS`, `JWT_KID_PREVIOUS`); `kid` lookup | auth-svc `/.well-known/jwks.json` | all verifiers (JWKS cache, breaker/retry in `bliss-auth`) | OK in source. Rotation not exercised. |
| Go `jwx` verifier (messaging-svc, notification-svc, graph-gw peers) vs `bliss-auth` (PyJWT semantics): tokens without `kid`, accepted algorithms, `exp:0`, missing `iat`/`sub` | Go services | notification-svc and messaging-svc Rust ports use `bliss-auth` | OPEN (BW2-03). notification-svc: Go required only `exp`; `bliss-auth` also requires `iat` and `sub` (auth-svc mints both, so real tokens are unaffected). messaging-svc: equivalence unproven; `auth.rs` reproduces the Go failure bodies. |
| Authz version guard: Redis `authz:v:<user>` (set-if-newer Lua, 2 h TTL), `authz:ready`, `orgsusp:<org>`, pub/sub `authz:changed`, `orgsusp:changed` | auth-svc `authz_publish.rs` (reconcile every 20 s; request middleware flushes before response, 503 `AUTHZ_PROPAGATION_PENDING` on failure) | `bliss-authz` in every service; ws-gateway pub/sub watcher | OK in source. Fail-fast window policy: Python `RearmOnReject` for Python-replacing services, Go `ProbeAfterWindow` default (D-05 confirm). Metric label `service="go-http"` is kept by notification-svc and messaging-svc (legacy label; rename is a question). |
| Internal calls: per-callee `X-Internal-Token` (constant-time compare, fail closed) | auth-svc, billing, messaging, integrations, task, telemetry internal routes | `bliss-internal-auth` | OK in source. Billing/auth/telemetry/task internals still take `org_id` from the URL (D-01 trust-boundary question). |
| ws-gateway signed internal push: Ed25519 JWT, body-bound, roles `delivery-svc` / `ws-gateway-peer` | delivery-svc `pushclient.rs` | ws-gateway `push.rs` | OK in source; `WS_GATEWAY_PUSH_SIGNING_KEY` / `WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC` must be provisioned (the non-production redrive overlay uses the legacy flag). |

### 2. Kafka

| Topic | Producer(s) | Consumer group(s) | Key / partitioner | State |
|---|---|---|---|---|
| `auth.events` | auth-svc outbox poller (lock `taskboard:auth:outbox-drain`, strips secrets for 7 event types, adds `outboxId`) | `email-worker` (earliest), `task-svc`, `notification-svc`, `messaging-svc`, `telemetry-svc` | key `userId`; legacy Python: **murmur2** | OK in source. |
| `task.events.v1` | task-svc outbox (lock `taskboard:task:outbox-drain`) | `notification-svc`, `email-worker-relay`, `messaging-svc-inbox-tasks`, `sticky-svc`, `telemetry-svc` | key = task id; **murmur2** | OK in source. |
| `messaging.events.v1` | messaging-svc outbox poller (LISTEN `outbox_wake` + 500 ms poll) | `delivery-svc`, `notification-svc`, `email-worker-relay`, `task-svc` | key = conversation/channel/call id; Go: **FNV-1a (kafka-go Hash)** | OK in source. |
| `billing.events.v1`, `billing.pricing_changed.v1` | billing-svc outbox (lock `taskboard:billing:outbox-drain`) | `notification-svc` | key `orgId` / `orgId:userId` / pricing key; **murmur2** | OK in source. Payloads carry no `eventId`. |
| `notification.events.v1` (+ `.dlq`) | notification-svc outbox (Go) | `delivery-svc` | key = recipient; FNV | OK in source. |
| `sticky.*` (pin/status events) | sticky-svc outbox, sticky-relay | task-svc consumers per legacy | **murmur2** for sticky-svc; sticky-relay stays FNV (legacy kafka-go) | see 2.1 |
| `routing.events.v1`, `region-bridge-dlq` | auth-svc capacity reporter (producer only in prod) | auth-svc routing consumer (dormant in prod); region-bridge | n/a | topics exist in prod `kafka-init`; no bridge deployed (region-bridge BLOCKED) |
| `email-worker-dlq`, `ws` park topic, `consumer_dead_letters` (DB) | email-worker (Python legacy: murmur2), delivery-svc park (Go: FNV) | operators | event id key | OK in source. |

#### 2.1 Partitioner finding (found in this phase; shared-crate change applied)
`bliss_kafka::Producer` hard-coded kafka-go's `Hash` (FNV-1a). The Python legacy producers (aiokafka `DefaultPartitioner`, Java murmur2 seed `0x9747b28c`) agree with FNV for only ~8.6 % of UUID keys at 12 partitions, so a mixed rollout or a rollback would split a key's events across partitions and lose per-key ordering. Applied in source: `bliss_kafka::partitioner::Partitioner::{KafkaGoHash (default), Murmur2}`, `Producer::partitioner(..)`, `bliss_outbox_worker::KafkaPublisher::partitioner(..)`, with Kafka's published murmur2 vectors as unit tests. Wired to `Murmur2`: task-svc, sticky-svc, integrations-svc, billing-svc, email-worker DLQ, auth-svc events poller (requested). Stays FNV: sticky-relay, ws-gateway/delivery park, notification-svc, messaging-svc (Go legacy). **Must be verified against a real broker with the legacy images** (no producer parity run has done so; the integrations differential could not see it because its two keys coincide under both functions at 3 partitions).

Other Kafka facts: acks=all + idempotent producer is new vs kafka-go (check the production ACL for `IDEMPOTENT_WRITE`); consumers commit after the whole batch, seek back on a transient failure; one `StuckTracker` per consumer task created outside the reconnect loop and zeroed only on a deliberate stop (alert `for: 30m`); outbox: broker ack precedes marking published, 600 attempts / 1 MiB quarantine, advisory-lock single drainer (notification-svc/messaging-svc legacy used concurrent `SKIP LOCKED` drainers — a difference).

### 3. Redis keys

| Namespace | Owner / users | Note |
|---|---|---|
| `authz:*`, `orgsusp:*` | auth-svc writes; all guards read | see 1 |
| `presence:u:<userId>` (zset, members `<nodeId>:<connId>`), `presence:o:<orgId>` (zset) | ws-gateway writes; email-worker reads (`ZRANGEBYSCORE`, 70 s staleness in email-worker vs 120 s gateway stale window — keep in step) | untagged keys only: neither Rust gateway nor delivery-svc supports Redis Cluster; both refuse a comma-separated URL at startup (Go builds a cluster client) |
| `outbox:user:*`, `node:*` (address cache) | delivery-svc writes; gateway reads | same untagged rule |
| `authrl:<METHOD>:<path>:<ip>` | auth-svc sensitive limiter | bucket-compatible with Python replicas |
| slowapi default buckets | Python services | **not** reproduced (D-06): Rust uses `<svc>:ratelimit:<label>:<user:ID|ip:ADDR>:<minute>` (sticky/task/telemetry/auth default); mixed rollout can allow up to the sum of both limits |
| `mc:up:{org}:{user}` | messaging-svc name cache (10 min) | |
| `rl:*` | Go messaging shared limiter | not ported (per-pod limits) |

### 4. HTTP conventions
* Python-replacing services: FastAPI `{"detail": ...}`, pydantic 422 shapes, Python `isoformat`; Go-replacing services (notification-svc, messaging-svc): `{"error":{code,message,requestId}}`, Go `http.Error` plain bodies for bearer failures, chi-style plain 404/405 in messaging-svc.
* `bliss_http_metrics::instrument` outermost for Python-style services; `go::instrument` for Go-style (notification-svc, ws-gateway where the layer is innermost as in Go).
* Security headers, CORS, request-id, body cap: ported per service (telemetry, task, sticky, integrations, notification, messaging, billing, auth, ws-gateway). OpenAPI (`/docs`) only sticky-svc; integrations/telemetry/others answer 404 (GAP).

### 5. Operational contracts
* Health/readiness: `/healthz`, `/readyz` per service (3 s bounds added to task-svc, ws-gateway, notification-svc, telemetry-svc); email-worker uses file heartbeats + `healthcheck` subcommand.
* Metrics: `http_requests_total`, `authz_check_total`, `kafka_consumer_*` stuck gauges, `db_pool_*` (integrations-svc added in this phase; **check other services**), `ws_*`, `outbox_*`. sticky-svc/integrations request/response size summaries are service-local pending a shared wiring.
* Tracing: OpenTelemetry is not ported anywhere (needs `opentelemetry*` crates not in the lock). W3C `traceparent` is produced only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set (legacy default is none); sticky-svc previously produced an invalid `traceparent` (u128 span id) — fixed in source.
* Dockerfiles non-root: new Dockerfiles (auth, billing, email-worker, notification, messaging) were modelled on the sibling files; **not built** and the non-root/read-only-fs claim has not been verified.
* DB role: `bliss-db` refuses a privileged / `BYPASSRLS` role outside `TB_ENV=development`. Billing staging connects as the bootstrap superuser and email-worker/notification/messaging production roles are unconfirmed — first start can be refused.
* Migrations: services run legacy migrations through `bliss_db::migrate` with the legacy lock keys; no new migration was written anywhere (RLS migrations await D-01/D-02).

### 6. Cross-service gaps that need action
1. Verify the partitioner choice against a real broker (2.1).
2. Rate limiting: D-06 decides bucket compatibility; until then every Rust limiter is a different store from slowapi.
3. Redis Cluster: unsupported in `bliss-redis`; Go services configured with several `REDIS_URL`s cannot be replaced until a cluster client exists.
4. JWT `aud` and Go-vs-Rust verifier equivalence (BW2-03).
5. New crates needed for full parity (cannot be hand-added to `Cargo.lock`): OpenTelemetry set, `lettre` (SMTP; email-worker refuses to start without it), a font/PNG renderer (auth captcha), S3/LiveKit clients (messaging), a NATS client (region-bridge, if migrated), and a time-zone crate (D-T1).
6. `meeting_stints` / `activity_*` purge gap in telemetry-svc is a legacy gap copied as-is.
