# Rust complete migration: audit and progress tracker

Started 2026-11-27 (Prod-Sid, working tree on the production VM). This is the first of the documents requested in the
master migration brief. It records what was **verified in this session** and what is only **carried forward from earlier
reports**. Nothing here upgrades a service's stage beyond the evidence cited.

Stage ladder used throughout (never skip a rung): **S** source implemented, **C** compiles, **U** unit tests pass,
**I** integration tests pass (real Postgres/Redis/Kafka), **P** functional parity validated (differential), **D** deployment
configured, **R** running in production, **V** production verified (business behaviour, not just a health check).

## 1. Service inventory and stage evidence (re-verified 2026-11-27 11:15 UTC)

Legacy LOC are non-test application lines in `services/<svc>`; Rust LOC are `.rs` lines under `rust-services/<svc>/src`.
Stage letters: S source, C compiles, U unit tests, I real-infrastructure integration tests, P differential parity, D deployment configured, R running in production,
V production behaviour verified. A letter appears only with evidence; "part" means partial and the limit is stated. **No service has V.** R is from `docker ps` at 11:15 UTC
(the whole VM rebooted at 11:11:01 UTC; all containers came back healthy, Kafka/Postgres/Redis volumes intact; that restart was not part of this work).

| Service | Legacy | Legacy LOC | Rust LOC | S | C | U | I | P | D | R | Notes (evidence and limits) |
|---|---|---|---|---|---|---|---|---|---|---|---|
| auth-svc | Python | ~22.6k | ~29.7k | yes | yes | yes | **yes, partial scope** | no | yes* | no (legacy) | I: **141/141 real-Postgres tests pass in the main tree** (05:39 UTC 2026-11-28) plus the shared-crate evidence (migration ledger on all 170 legacy files, RLS, Cryptor interop both directions, 1,746 items, 0 mismatches). Not covered: MFA, org suspension gate and authz-version propagation (need Redis), audit integrity, org lifecycle/purge, admin panel, most invite and owner-governance tests; CAPTCHA off. No differential harness yet. R7 (refresh-token reuse race) open: `R7-refresh-token-reuse-race.md`. Another session's uncommitted edits to `captcha.rs`, `routes/{auth,orgs}.rs`, `security.rs`, `service.rs`, `validate.rs` are in the tree and are what the suite ran against |
| billing-svc | Python | ~5.6k | ~11.1k | yes | yes | yes | yes | no | yes* | no (legacy) | I: 13/13 real-Postgres tests (after 5 test-defect fixes). P: harness being written |
| messaging-svc | Go | ~52.4k | ~35.3k | **part** | yes | yes | yes (core) | no | no (exception) | no (legacy `3d28c0ce-meetfix1`) | S lacks most of external mail: slices 1 (store/entitlement/quota) and 2 (OAuth, SSRF netguard, token refresh) are done in an agent worktree, slices 3-6 (IMAP, SMTP, MIME, attachments, ClamAV, sync workers, API routes) NOT started (~7k Go lines left). In that worktree: 246 lib tests and 29/29 real-Postgres extmail tests pass; no real provider was used. I: 33/33 real-Postgres tests of the existing Rust features (main tree). Meeting-presence guard kept; no-time wrapper aligned with approved branch |
| task-svc | Python | ~8.9k | ~15.9k | yes | yes | yes | yes | no | yes* | no (legacy) | I: 36/36 real-Postgres tests (after fixture fixes). P: harness being written. D-T1: recurrence deadline rules are 501 in Rust (open owner decision) |
| notification-svc | Go | ~5.0k | ~6.3k | yes | yes | yes | yes | no | yes* | no (legacy) | I: real-Postgres suite passes. P: harness being written |
| ws-gateway (+delivery-svc, outbox-redrive) | Go | ~12.7k | ~15.5k | yes | yes (incl. new `healthcheck`) | yes | yes (Redis suite) | no | overlay only (opt-in) | no (legacy) | `healthcheck` compiled and clippy-clean, never run in a container |
| email-worker | Python | ~4.8k | ~8.0k | yes | yes | yes | yes | no | yes | yes (health only) | P: harness being written |
| integrations-svc | Python | ~5.4k | ~7.1k | yes | yes | yes | yes | **part** | yes | yes (health only) | P: 215 steps, 0 unexpected, **mock providers only**; 5 registered differences, owner sign-off open |
| telemetry-svc | Python | ~7.0k | ~14.1k | yes | yes | yes | yes | no | yes | yes (health only) | P: harness being written |
| sticky-svc | Python | ~2.6k | ~3.4k | yes | yes | yes | yes | **part** | yes | yes (health only) | P: 17 pass, 1 DIFF classified (legacy defect corrected, sign-off open); one case was an artifact of an older legacy image |
| sticky-relay | Go | ~0.8k | ~1.6k | yes | yes | yes | yes (real Kafka) | **yes** (26/26) | yes | yes (health only) | parity against a scripted sticky-svc, not the real one |
| doc-converter | Python | ~0.6k | ~2.7k | yes | yes | yes | no | no | yes | yes (health only) | its parity harness always runs an image build, so it was not run |
| graph-gw | Node/TS | ~1.9k | ~(new) | yes | yes | yes (117 in worktree) | n/a (no DB) | **part** | overlay written, never built | no (Node) | In an agent worktree, **not yet in the main tree**. Differential vs the running legacy gateway (before the follow-up edits): 265 requests x 5 configs, 41 differences all classified, 0 unexpected. Follow-up code (multipart parser, enum-literal rule, frontend-document and concurrent-tenant harness cases) is written but **uncompiled and unrun**, so those gaps are open; new unclassified difference: legacy 431 for URLs over ~16 KB |
| region-bridge | Go | ~2.4k | none | no | - | - | - | - | n/a (not in prod compose) | no | owner decision: investigate/plan only; retirement blocked on V1-V3 |

`*` = overlay present and in `RUST_DEFAULT_SERVICES`, uncommitted, nothing deployed. Every "no" under P means **no differential evidence exists today**.

## 2. Blockers found (exact)

| # | Service | Blocker | Needed to clear |
|---|---|---|---|
| B1 | messaging-svc | External mail (`internal/extmail/**`, store `extmail_*`, api `extmail*.go`, ~17k Go lines incl. tests: IMAP, SMTP, OAuth for Gmail/Outlook, MIME, sync workers, ClamAV, SSRF guard, attachments) is **not fully ported**: slice 1 (store/entitlement/quota) is in an agent worktree with 3 local commits made before the no-commit rule; later slices pending. Rust `load_ext_mail` still refuses `EXTMAIL_ENABLED=true` and `.env.prod` sets it, so Rust messaging-svc cannot run in prod. The refusal must stay until every capability is implemented AND validated. | Finish slices 2-6 with fakes for providers; real IMAP/SMTP/OAuth parity cannot be shown from here. |
| B2 | ws-gateway | `ws-gateway healthcheck` and overlay added today; source never compiled. Singleton with live sockets. | Compile + run in a throwaway container; roll out at a quiet time. |
| B3 | all | Integration evidence now exists for every service that has a runner (section 4). **Differential parity** exists only for sticky-relay, integrations-svc (mock providers) and sticky-svc; graph-gw partially. auth-svc has no behavioural tests. | Parity harnesses for auth, billing, task, notification, messaging, ws-gateway, telemetry, email-worker (agents working); auth-svc integration tests (agent working). |
| B4 | graph-gw | Node GraphQL gateway. **Owner decision 2026-11-27: migrate completely to Rust with async-graphql.** Port in progress (agent worktree, see section 7). | Finish port + golden-query parity. |
| B5 | region-bridge | **Owner decision 2026-11-27: investigate; prepare retirement plan if unused; do not delete.** Evidence: `region-bridge-retirement-evidence.md`. Unused on this VM; verification NOT complete (V1 other host unreachable, V2 intent, V3 DLQ data). | Owner/ops to close V1-V3; then execute the plan. |
| B6 | tooling | Resolved: toolchain image rebuilt 2026-11-27 and gates run. NOTE the VM rebooted at 11:11 UTC, which killed all in-flight agents and background runs; they were resumed from their transcripts and worktrees. | none |
| B7 | deploy / images | Building Rust **service** images on this production host was denied twice by the session's permission classifier (ws-gateway image earlier; the four auth/billing/task/notification images on 2026-11-27 under a non-deploy tag). Not retried or worked around. Consequence: container-startup, health and DB-connectivity checks for those four Rust images are **not done**, and nothing in this migration has been deployed. The toolchain image build and all test containers were allowed. | Owner either permits those image builds (or runs `make prod-deploy`, which builds them and falls back visibly per service), or builds them on a separate build host. |

## 3. What changed today (all uncommitted, working tree of Prod-Sid)

Deployment configuration
* `docker-compose.rust.d/{auth-svc,billing-svc,task-svc,notification-svc,ws-gateway}.yml` added; `RUST_DEFAULT_SERVICES` now has ten services
  (adds the four above). ws-gateway is opt-in until B2 clears.
* `rust-services/ws-gateway/src/bin/ws-gateway.rs`: `healthcheck` subcommand; `main` returns `ExitCode` (compiles, clippy clean; not yet run in a container).
* `scripts/ci/check-rust-first.sh` + `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt` + a `rust-first-policy` job in `.github/workflows/rust-services.yml`:
  a prod service that is neither a Rust default nor an approved, unexpired exception fails CI (negative cases verified locally; workflow not executed on GitHub).

Verification tooling and test fixes (no service production code was changed to make a test pass)
* `rust-services/tools/dev/itest-infra.sh` (isolated PG17/Redis/Kafka helper; written, not used by the runs below, which used the repo's per-service runners).
* Test fixes: billing-svc (order ids, renewal anchor), telemetry-svc (old partition), messaging-svc (reconnect assertion), task-svc (enum value, fixture
  `status_version`, two-org user reuse, `--no-fail-fast` in the runner); `bliss-db` checksum reference regenerated (+1 file, additive only);
  `cargo fmt -p messaging-svc`.

Docs
* This file, `region-bridge-retirement-evidence.md`, `rust-first.md`, `MIGRATION_STATUS.md`.

Every fallback is visible: `deploy_rust_rollout` prints the container log tail and a `FALLING BACK` warning, and
`make prod-rust-status` shows the image each service runs. A fallback must be reported as "not migrated", never as done.

## 4. Gate plan and status

Run 2026-11-27 on the working tree (HEAD 59570c3c plus the uncommitted changes listed in section 3), toolchain image
`bliss-rust-toolchain:1.100.0` rebuilt that day, every cargo call serialised under `~/.cache/bliss-cargo.lock`.

| Gate | Result |
|---|---|
| `cargo fmt --all --check` | **failed at first** on messaging-svc (livekit/metrics/main/config/calls_*, from commit 59570c3c); fixed with `cargo fmt -p messaging-svc`; now clean |
| `cargo check --workspace --locked --all-targets` | green (4m); includes the new `ws-gateway healthcheck` (B2: compiles) |
| `cargo clippy --workspace --all-targets --locked -D warnings` | green |
| `cargo test --workspace --locked` | 1423 passed, 142 ignored, **1 failed**: `bliss-db` checksum reference lacked `messaging-svc/0049_call_participant_sfu_missing.sql`; regenerated (170 files vs 169, additive only: 0 removed, 0 changed) |
| Migration ledger vs real Postgres 17 (`bliss-db/tests/run-db-tests.sh`) | pass: migrate_pg 7/7 (all legacy service migrations apply, checksums match Python's ledger, racing replicas apply once), migration_checksums 2/2, rls 13/13; bliss-crypto pg_dek_store 8/8, python_interop 5/5. **Scope:** throwaway DB, not the production ledger |
| Real-infrastructure integration (isolated PG/Redis/Kafka, internal network, tmpfs) | see table below |
| Differential parity | sticky-relay, integrations-svc, sticky-svc run (see below); `tools/parity-runner`/`response-diff` and all other services not run |
| Load (`tools/loadgen`) and resource measurements | not run |
| Docker image builds for auth/billing/task/notification/ws-gateway | not run (build was blocked by the session classifier; the deploy path builds them) |

### Real-infrastructure integration runs (2026-11-27)

Every repo-provided runner was executed against throwaway infrastructure (own internal docker network, tmpfs, random credentials, containers removed afterwards).
These tests were written without a compiler and had never run, so a first run found test defects; **each defect is listed below and none was a service defect**
(the services' own code was not changed to make any test pass).

| Runner | Final result | First-run findings (all fixed in the tests, uncommitted) |
|---|---|---|
| crates/bliss-redis | pass | |
| crates/bliss-kafka | pass (9/9, incl. SASL SCRAM-256/512) | |
| crates/bliss-auth, crates/bliss-authz | pass | |
| crates/bliss-crypto interop (real Python `Cryptor` from `task-board/auth-svc:3d28c0ce`) | pass: image `crypto.py` byte-identical to repo; Rust reads Python's corpus; Python verified 1,746 Rust-produced items, 0 mismatches | runner needed `LEGACY_IMAGE` (its default image tag was pruned) |
| notification-svc (PG), email-worker (PG), integrations-svc (PG) | pass | |
| telemetry-svc (PG, Redis) | pass | test wrote a 30-day-old row with no partition (`ensure_activity_partitions()` only creates yesterday..+N) |
| sticky-svc (PG, Redis, Kafka), ws-gateway (Redis) | pass | |
| billing-svc (PG) | pass 13/13 | 4 tests shared one hard-coded UNIQUE AEIV order id; 1 renewal test depended on the calendar day (anchor day) |
| messaging-svc (PG) | pass 33/33 | one step over-asserted `restored=true` for an already-open row (Go returns false too) |
| task-svc (PG) | pass 36/36 | `assignee_status='DONE'` is not an enum value; fixtures omitted `status_version` (Python and Rust both start rows at 0); a test reused users across two orgs (`user_projection` is keyed by user_id); runner now `--no-fail-fast` |
| **auth-svc** | **no integration tests exist** | gap: complimentary grants, billing sync, AEIV, entitlements have no real-DB test |

Scope of "pass": the repo's own `#[ignore]` tests against throwaway infrastructure. This is I-level evidence (integration), not P (differential parity) and not
verification of production data or traffic.

### Differential parity runs (2026-11-27)

Legacy image vs Rust image, identical scripted scenarios, throwaway infrastructure on `--internal` networks, no production contact. Images: legacy
`task-board/<svc>:63ecf26b` vs Rust `task-board/<svc>-rust:3d28c0ce` (already on the host; nothing was built for these runs).

| Service | Harness | Result |
|---|---|---|
| sticky-relay | `tests/parity/run-system-parity.sh` (real Kafka, scripted sticky-svc) | 26/26 checks identical: Kafka records, per-partition order, partitions, field order, request shapes, log lines, `/healthz`, `/metrics` |
| integrations-svc | `tests/differential/run-differential.sh` (real PG + FORCE RLS, real Redis authz guard, real Kafka, TLS **mock** providers) | 16 scenarios, 215 steps, 210 identical, 26 pre-registered accepted differences, **0 unexpected**, 28 DB sections compared (decrypted with the real legacy Cryptor); kafka/redis outage and graceful-shutdown scenarios included. NOT real Google/Microsoft/Slack |
| sticky-svc | `tests/differential/run-differential.sh` (HTTP contract matrix) | 17 PASS, 1 DIFF: `invalid_org` (a token with a malformed `org_id` claim): legacy Python answers **500** (unhandled DB error), Rust answers 401 "missing claims". Already recorded as a legacy defect in `analysis/SERVICE_BY_SERVICE_FINDINGS.md`; classified accepted/intentional. The script exits 1 because it does not know that |
| doc-converter | `tests/parity/run-parity.sh` | not run: the harness always does a `docker build` (LibreOffice base) |
| auth, billing, task, notification, messaging, ws-gateway, telemetry, email-worker, graph-gw | none exists or not run | **no differential evidence** for these |

### Parity finding: messaging-svc meeting presence

The Rust `mark_joined_from_sfu_at` refuses to let a stale or untimed webhook join re-open a closed roster row or replace its session id. The Go in
Prod-Sid (59570c3c) does **not** have that guard; the Go on the unmerged branch `meeting-reconciliation-review-2026-11-26` (dc0778a7, worktree
`~/.copilot/session-state/.../meeting-release-checkout`) does, and its test `TestReconcile_StaleJoinAfterClosureCannotReplaceSessionOrReopen` matches the Rust
behaviour. So Rust is aligned with the pending branch, not with what Prod-Sid currently deploys. Owner decision needed: merge that branch (then Rust and Go agree)
or remove the guard from Rust.

## 5. Work order (dependency-ordered)

1. Finish toolchain image; run fmt/check/clippy/test on HEAD + today's edit. (B6, B2)
2. Throwaway-infra integration run for the four newly defaulted services, auth-svc first (migration ledger). (B3)
3. Port external mail into messaging-svc, in slices: config/entitlement + store, OAuth + SSRF guard, IMAP sync worker,
   SMTP send + staging, attachments + ClamAV, API routes, worker wiring. Remove the boot refusal only when all slices pass. (B1)
4. Differential parity per service against the legacy build on the same data. (B3)
5. ws-gateway rollout; messaging-svc overlay + default once B1 and step 4 are done. (B2, B1)
6. Owner decisions on graph-gw and region-bridge, then port or retire. (B4, B5)
7. CI/CD enforcement: build all Rust images, compose validation, fail on an unapproved Go/Python/Node service image. (not started)
8. Remaining reports: IMPLEMENTATION, PARITY, DEPLOYMENT_VERIFICATION, ROLLBACK_PROCEDURE, FINAL_COMPLETION (to be written as evidence exists; none is claimed complete).

## 6. Resuming

State lives in the working tree (uncommitted) and in this file. Re-read section 2 and 4 first. The toolchain build log is in the
session scratchpad; rebuild with `docker build -f rust-services/docker/toolchain.Dockerfile -t bliss-rust-toolchain:1.100.0 rust-services/docker`.
Never recreate Postgres/Redis/Kafka/Caddy; Kafka data is on the `kafkadata` volume.

## 7. Progress log

| Date | Milestone | Evidence level |
|---|---|---|
| 2026-11-27 | Owner decisions: graph-gw migrates (async-graphql); region-bridge investigate/plan only; no production deploy without explicit authorization | decision |
| 2026-11-27 | region-bridge dependency investigation written: `region-bridge-retirement-evidence.md` (read-only; nothing changed) | evidence from tree + `docker ps -a` on this VM only |
| 2026-11-27 | `rust-services/tools/dev/itest-infra.sh` written (isolated PG17/Redis7.4/Kafka3.9; internal network, tmpfs, labelled, random creds) | source only, not yet run |
| 2026-11-27 | Toolchain image `bliss-rust-toolchain:1.100.0` rebuilt | done |
| 2026-11-27 | Workspace gates run (see section 4): check/clippy PASS; tests 1424 pass after fixing the stale checksum reference; fmt initially failed on messaging-svc (formatting only), since formatted by a concurrent session and re-checked PASS | run, real results |
| 2026-11-27 | Real-Postgres migration-ledger verification incl. auth-svc migrations | PASS, 109 tests |
| 2026-11-27 | graph-gw Rust port by a worktree agent (a duplicate resume briefly ran two instances in one worktree; stopped and restarted as one) | in progress, no result yet |
| 2026-11-27 | messaging-svc external-mail port started by a worktree agent, slices 1-6 | in progress, no result yet |

Concurrency rule for builds on this host: every cargo invocation goes through `flock -w 7200 ~/.cache/bliss-cargo.lock tools/dev/cargo.sh ...`
with `BLISS_RUST_CPUS=4 BLISS_RUST_MEM=6g`, so builds from different sessions never overlap (RAM is shared with production).
| 2026-11-27 | All 16 repo integration runners pass on throwaway PG/Redis/Kafka (first-run failures were all test defects, fixed) | I-level, section 4 |
| 2026-11-27 | bliss-crypto interop with the production Python Cryptor, both directions, 1,746 items, 0 mismatches | I/P for crypto |
| 2026-11-27 | Differential parity: sticky-relay 26/26, integrations-svc 0 unexpected of 215 steps (mock providers), sticky-svc 17 pass + 1 documented legacy-bug diff | P for those three only |
| 2026-11-27 | Rust-first CI policy check + approved-exceptions file | enforcement, local only |
| 2026-11-27 | auth-svc real-DB integration tests started by a worktree agent (none existed) | in progress |

| 2026-11-27 11:11 | VM rebooted; all agents and background runs died; agents resumed from transcripts (one duplicate-instance incident each for graph-gw and extmail earlier, resolved) | operational |
| 2026-11-27 11:25 | Agent status reports collected (see section 9) | reports, not new evidence |

| 2026-11-28 | Host: hypervisor shut the production VM down twice after parallel build/test load; memory guard added to `cargo.sh`; agents sequential | `RUST_MIGRATION_BLOCKERS.md` E |
| 2026-11-28 | Owner decisions 1-6 received. Applied: `donations.md` restored (single path); local Go aligned with the reviewed meeting branch (4 files, uncommitted, not yet run); Rust race test added (not yet run); rollout drains legacy replicas for services with incompatible rate limiters (never executed); per-difference review written; region-bridge not retired, host checker written and validated, other VPS blocked | `RUST_MIGRATION_BLOCKERS.md` F-H, `RUST_MIGRATION_DIFFERENCES_REVIEW.md` |

## 8. Not done / next

* auth-svc integration tests (agent running); differential parity for auth, billing, task, notification, messaging, ws-gateway, telemetry, email-worker (no harness yet).
* messaging-svc external mail (agent running; slices in its own worktree), graph-gw port (agent running).
* Jenkins/release pipeline still builds only the legacy images, and registry/PRELOADED deploys are legacy-only by design (`Makefile`); switching releases to Rust images
  must wait for parity evidence and a verified rollback rehearsal. Not changed today.
* Load/performance tests, rollback rehearsal, monitoring/alert verification: not run.
* Production deployment: not performed (requires explicit authorization).
* Open owner questions: meeting-presence guard branch (section 4), region-bridge V1-V3, stray deletion of tracked `donations.md` at the repo root (09:57 UTC, not by this work; restore with `git checkout -- donations.md` if unintended).

## 9. Agent reports collected 2026-11-27 11:25 UTC (what each worktree actually holds; all uncommitted except where noted)

| Agent / worktree | Delivered | Ran | Not done |
|---|---|---|---|
| graph-gw (`agent-a8957afe...`) | Crate (~25 modules), Dockerfile + compose overlay never built, doc; 1 earlier local commit | 117 tests, fmt, clippy, cargo deny, legacy vitest 12/12, differential harness vs real legacy Node gateway (before the follow-up edits) | follow-up code uncompiled: multipart, enum literal, frontend-document test, concurrent-tenant test, parity-matrix update |
| messaging extmail (`agent-a74b8c45...`) | slices 1-2 (store, entitlement, OAuth, token refresh, SSRF netguard, limited conn); bliss-crypto byte API (additive); 3 earlier local commits | bliss-crypto 59 + interop, messaging lib 246, extmail real-PG 29/29, check clean, clippy (after slice 1 only) | slices 3-6; clippy after slice 2; cargo deny on new deps; doc not updated for slice 2; EXTMAIL_ENABLED refusal **still in place** (correct) |
| auth-svc tests (`agent-abcb9992...`) | 141 real-PG tests + runner + doc (final report 2026-11-28; integrated into the main tree) | 141/141 twice in the worktree, then 98/43 and finally 141/141 in the main tree after the reserved-TLD fixture fix | MFA, Redis-dependent behaviour, audit integrity, org lifecycle, admin panel, owner governance, invites |
| task-svc parity (`agent-a12607ff...`) | inventory doc (41 routes, 4 workers, 1 consumer group, 10 event types), partial harness (no driver.py) | nothing compared | all scenarios |
| billing + notification parity (`agent-a6c5136c...`) | 2 inventory docs (billing 28 routes/4 jobs/2 topics; notification 11 routes/7 jobs), fake provider + 2 supervisor tests (never compiled) | nothing compared | runner, driver, corpus, notification fakes |
| telemetry + email-worker parity (`agent-aa0f3d70...`) | 2 inventory docs (telemetry 13 endpoints/10 workers; email-worker 0 endpoints/2 consumers/13 events), telemetry infra script; no email-worker harness | one boot test: legacy and Rust telemetry images both reach /readyz on fresh migrated DBs | driver.py, email-worker harness (no fake SMTP), all comparisons |

Common cause of the thin parity results: the host reboot and session restarts interrupted the agents, and every cargo call queued behind one shared lock.
